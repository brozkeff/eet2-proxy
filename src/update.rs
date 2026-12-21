use std::io::{Read, Seek, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;
use sigstore_verify::trust_root::{SIGSTORE_PRODUCTION_TRUSTED_ROOT, TrustedRoot};
use sigstore_verify::types::{Bundle, SignatureContent};
use sigstore_verify::{VerificationPolicy, Verifier};

const REPO: &str = "brozkeff/eet2-proxy";
const REPO_ID: &str = "1504559301";
const MAX_BINARY: usize = 64 * 1024 * 1024;
const MAX_METADATA: usize = 1024 * 1024;

#[cfg(target_os = "macos")]
const ASSET: &str = "eet2-wrapper-aarch64-apple-darwin";
#[cfg(target_os = "linux")]
const ASSET: &str = "eet2-wrapper-x86_64-unknown-linux-musl";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Statement {
    predicate_type: String,
    subject: Vec<Subject>,
}

#[derive(Deserialize)]
struct Subject {
    name: String,
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured(super::tls_config()?)
        .user_agent(concat!("eet2-wrapper/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(90))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() == 1
                && matches!(
                    attempt.url().host_str(),
                    Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
                )
                && attempt.url().scheme() == "https"
            {
                attempt.follow()
            } else {
                attempt.error("unexpected GitHub redirect")
            }
        }))
        .build()?)
}

async fn download(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    output: &mut impl Write,
) -> Result<()> {
    let mut response = client
        .get(url)
        .send()
        .await
        .context("GitHub download failed")?
        .error_for_status()
        .context("GitHub returned an error")?;
    ensure!(response.status().is_success(), "unexpected GitHub response");
    let mut size = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .context("GitHub download interrupted")?
    {
        size += chunk.len();
        ensure!(size <= limit, "GitHub download exceeds size limit");
        output.write_all(&chunk)?;
    }
    Ok(())
}

fn newer_version(release: &Release, current: &Version) -> Result<Option<Version>> {
    ensure!(
        !release.draft && !release.prerelease,
        "expected a stable release"
    );
    let version = Version::parse(
        release
            .tag_name
            .strip_prefix('v')
            .context("release tag must start with v")?,
    )
    .context("invalid release version")?;
    ensure!(version.pre.is_empty(), "expected a stable release tag");
    Ok(version.cmp_precedence(current).is_gt().then_some(version))
}

fn verify(artifact: impl Read, bundle: &str, tag: &str, asset: &str) -> Result<()> {
    let bundle = Bundle::from_json(bundle).context("invalid Sigstore bundle")?;
    let ref_name = format!("refs/tags/{tag}");
    let workflow = format!("https://github.com/{REPO}/.github/workflows/release.yml@{ref_name}");
    let policy = VerificationPolicy::new(workflow, "https://token.actions.githubusercontent.com");
    let roots = TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT)?;
    let verified = Verifier::new(&roots)?
        .verify_reader(artifact, &bundle, &policy)
        .context("Sigstore attestation verification failed")?;

    let claims = &verified
        .certificate()
        .context("missing signer certificate")?
        .ci_claims;
    ensure!(
        claims.source_repository_identifier.as_deref() == Some(REPO_ID)
            && claims.source_repository_ref.as_deref() == Some(ref_name.as_str()),
        "attestation repository or tag does not match the release"
    );

    // The verifier binds the digest to the signed statement. Require its sole
    // subject to also name the exact platform asset selected for this update.
    let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
        anyhow::bail!("expected a signed build provenance statement");
    };
    let statement: Statement = serde_json::from_slice(envelope.payload.as_ref())?;
    ensure!(
        statement.predicate_type == "https://slsa.dev/provenance/v1"
            && matches!(statement.subject.as_slice(), [subject] if subject.name == asset),
        "attestation does not describe the expected release asset"
    );
    Ok(())
}

pub async fn run() -> Result<()> {
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let client = client()?;
    let mut release = Vec::new();
    download(
        &client,
        &format!("https://api.github.com/repos/{REPO}/releases/latest"),
        MAX_METADATA,
        &mut release,
    )
    .await?;
    let release: Release =
        serde_json::from_slice(&release).context("invalid GitHub release data")?;
    let Some(version) = newer_version(&release, &current)? else {
        println!("No newer stable release is available (installed: {current}).");
        return Ok(());
    };

    let executable = std::env::current_exe()?.canonicalize()?;
    let base = format!(
        "https://github.com/{REPO}/releases/download/{}",
        release.tag_name
    );
    let mut bundle = Vec::new();
    download(
        &client,
        &format!("{base}/{ASSET}.sigstore.json"),
        MAX_METADATA,
        &mut bundle,
    )
    .await
    .context("could not download the build attestation")?;
    let bundle = String::from_utf8(bundle)?;
    install(&client, &base, &executable, &bundle, &release.tag_name)
        .await
        .with_context(|| format!("could not update {}", executable.display()))?;
    println!(
        "Updated eet2-wrapper from {current} to {version}. Restart any running service to use it."
    );
    Ok(())
}

async fn install(
    client: &reqwest::Client,
    base: &str,
    executable: &Path,
    bundle: &str,
    tag: &str,
) -> Result<()> {
    let installed = std::fs::File::open(executable)?;
    installed
        .try_lock()
        .context("could not lock the installed executable")?;
    let original = installed.metadata()?;
    let directory = executable
        .parent()
        .context("executable has no parent directory")?;
    let mut candidate = tempfile::NamedTempFile::new_in(directory)?;
    download(
        client,
        &format!("{base}/{ASSET}"),
        MAX_BINARY,
        &mut candidate,
    )
    .await?;
    replace_verified(candidate, executable, &original, bundle, tag, ASSET)
}

fn replace_verified(
    mut candidate: tempfile::NamedTempFile,
    executable: &Path,
    original: &std::fs::Metadata,
    bundle: &str,
    tag: &str,
    asset: &str,
) -> Result<()> {
    candidate.rewind()?;
    verify(&mut candidate, bundle, tag, asset)?;
    candidate
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(
            original.permissions().mode() & 0o777,
        ))?;
    candidate.as_file().sync_all()?;

    let current = executable.symlink_metadata()?;
    ensure!(
        current.dev() == original.dev() && current.ino() == original.ino(),
        "installed executable changed during the update"
    );
    candidate.persist(executable).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
        }
    }

    #[test]
    fn selects_only_a_newer_stable_version() {
        let current = Version::parse("0.3.0").unwrap();
        assert!(
            newer_version(&release("v0.3.1"), &current)
                .unwrap()
                .is_some()
        );
        for tag in ["v0.2.0", "v0.3.0", "v0.3.0+build"] {
            assert!(newer_version(&release(tag), &current).unwrap().is_none());
        }
        for tag in ["v0.4.0-rc.1", "latest", "v0.3"] {
            assert!(newer_version(&release(tag), &current).is_err());
        }
    }

    #[tokio::test]
    async fn interrupted_download_preserves_installed_binary() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("eet2-wrapper");
        std::fs::write(&executable, b"installed").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut connection, _) = listener.accept().await.unwrap();
            let mut request = BufReader::new(&mut connection);
            let mut line = String::new();
            loop {
                line.clear();
                assert_ne!(request.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\npartial")
                .await
                .unwrap();
            connection.shutdown().await.unwrap();
        });
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(crate::tls_config().unwrap())
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let error = install(&client, &base, &executable, "", "v0.3.1")
            .await
            .unwrap_err();
        server.await.unwrap();
        assert!(format!("{error:#}").contains("GitHub download interrupted"));
        assert_eq!(std::fs::read(&executable).unwrap(), b"installed");
        assert_eq!(directory.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    #[ignore = "requires an actual release binary and its Sigstore bundle"]
    fn verifies_release_attestation() {
        let binary = std::env::var("EET2_TEST_BINARY").unwrap();
        let asset = Path::new(&binary).file_name().unwrap().to_str().unwrap();
        let bundle = std::fs::read_to_string(std::env::var("EET2_TEST_BUNDLE").unwrap()).unwrap();
        let tag = std::env::var("EET2_TEST_TAG").unwrap();
        let artifact = std::fs::read(&binary).unwrap();
        assert!(verify(artifact.as_slice(), &bundle, "v99.0.0", asset).is_err());
        assert!(verify(artifact.as_slice(), &bundle, &tag, "wrong-platform").is_err());
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("eet2-wrapper");
        std::fs::write(&executable, b"installed").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o751)).unwrap();
        let original = executable.metadata().unwrap();
        let mut modified = artifact.clone();
        modified[0] ^= 1;
        let mut candidate = tempfile::NamedTempFile::new_in(&directory).unwrap();
        candidate.write_all(&modified).unwrap();
        assert!(replace_verified(candidate, &executable, &original, &bundle, &tag, asset).is_err());
        assert_eq!(std::fs::read(&executable).unwrap(), b"installed");
        let mut candidate = tempfile::NamedTempFile::new_in(&directory).unwrap();
        candidate.write_all(&artifact).unwrap();
        replace_verified(candidate, &executable, &original, &bundle, &tag, asset).unwrap();
        assert_eq!(std::fs::read(&executable).unwrap(), artifact);
        assert_eq!(
            executable.metadata().unwrap().permissions().mode() & 0o777,
            0o751
        );
    }
}
