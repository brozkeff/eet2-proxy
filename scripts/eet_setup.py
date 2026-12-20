# /// script
# requires-python = ">=3.12"
# dependencies = ["cryptography", "tomlkit"]
# ///
"""Read the EIČ from an EET PKCS#12 bundle and save client settings."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

import tomlkit
from cryptography import x509
from cryptography.exceptions import UnsupportedAlgorithm
from cryptography.hazmat.primitives.serialization.pkcs12 import load_pkcs12
from eet_common import DEFAULT_CONFIG, config_path, unit_id, validate_eic
from tomlkit.exceptions import TOMLKitError
from tomlkit.items import InlineTable, Table


def certificate_eic(certificate: Path, password_file: Path) -> str:
    archive = certificate.read_bytes()
    password = password_file.read_bytes()
    password = (
        password.removesuffix(b"\r\n")
        if password.endswith(b"\r\n")
        else password.removesuffix(b"\n")
    )
    try:
        bundle = load_pkcs12(archive, password)
    except (ValueError, UnsupportedAlgorithm) as error:
        raise ValueError(
            "Could not open PKCS#12. Check the bundle and its password file."
        ) from error
    if bundle.cert is None or bundle.key is None:
        raise ValueError("The PKCS#12 must contain a certificate and private key.")
    names = bundle.cert.certificate.subject.get_attributes_for_oid(
        x509.NameOID.COMMON_NAME
    )
    if len(names) != 1 or not isinstance(names[0].value, str):
        raise ValueError("Expected one EIČ in the certificate's common name.")
    return validate_eic(names[0].value)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=DEFAULT_CONFIG)
    parser.add_argument("--cert", type=Path, help="Override pkcs12_path.")
    parser.add_argument("--password-file", type=Path, help="Override password_file.")
    parser.add_argument("--unit", help="Evidenční jednotka ID assigned in DIS+.")
    args = parser.parse_args()
    config = args.config.expanduser().resolve()

    try:
        original = None
        if config.exists():
            original = config.read_bytes()
            document = tomlkit.parse(original.decode("utf-8"))
        elif args.cert and args.password_file:
            document = tomlkit.document()
            document["environment"] = "production"
        else:
            raise ValueError(
                f"{config} is missing. Supply --cert and --password-file to create it."
            )

        for key, override in (
            ("pkcs12_path", args.cert),
            ("password_file", args.password_file),
        ):
            if override is not None:
                document[key] = str(override.expanduser().absolute())
            if not isinstance(document.get(key), str):
                raise TypeError(
                    f"Set {key} in {config} or supply its command-line option."
                )

        eic = certificate_eic(
            config_path(config, str(document["pkcs12_path"])),
            config_path(config, str(document["password_file"])),
        )
        print(f"Certificate EIČ: {eic}")
        client = document.setdefault("client", tomlkit.table())
        if not isinstance(client, (Table, InlineTable)):
            raise TypeError("Expected a [client] table.")
        saved_unit = (
            client.get("id_jednotky") if client.get("eic_popl") == eic else None
        )
        unit = args.unit or (str(saved_unit) if saved_unit is not None else None)
        if unit is None:
            unit = input("Evidenční jednotka ID from DIS+: ").strip()

        client["eic_popl"] = eic
        client["id_jednotky"] = unit_id(unit)
        print(f"DIS+ unit ID: {client['id_jednotky']}")
        updated = tomlkit.dumps(document).encode("utf-8")
        if updated == original:
            print(f"Settings already saved in {config}")
            return

        config.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with TemporaryDirectory(dir=config.parent) as temp:
            path = Path(temp) / config.name
            path.write_bytes(updated)
            path.chmod(0o600)
            path.replace(config)
        print(f"Saved to {config}")
        if args.cert or args.password_file:
            print("Restart the proxy if its credential paths changed.")
    except (
        EOFError,
        OSError,
        TypeError,
        ValueError,
        TOMLKitError,
    ) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
