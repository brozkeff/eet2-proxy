FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5

LABEL org.opencontainers.image.licenses="EUPL-1.2"
COPY LICENSE /usr/share/licenses/eet2-wrapper/LICENSE
COPY --chmod=755 dist/x86_64-unknown-linux-musl/eet2-wrapper /usr/local/bin/eet2-wrapper
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/eet2-wrapper"]
CMD ["serve"]
