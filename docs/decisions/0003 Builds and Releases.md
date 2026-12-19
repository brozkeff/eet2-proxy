---
status: Accepted
date: 2026-12-19
responsible: Project maintainers
accountable: Project maintainers
---
# Builds and Releases

## Context and Problem Statement

Development starts on an Apple Silicon Mac. Operators need standalone
binaries for macOS, Linux, and Windows. The first prototype release is
planned as 0.1.0.

## Considered Options

1. Use scripts shared by local builds and GitHub Actions.
2. Build release binaries only on hosted runners.

## Decision Outcome

Build on the Mac first using the native Apple toolchain, Zig for Linux
musl, and MinGW for Windows. GitHub Actions calls the same build and check
scripts. Publication requires an enabled release flag and a manually
selected version tag that matches the package and changelog.

### Consequences

The Mac can build all three targets. Running the Linux and Windows
artifacts still needs those environments. Development remains untagged,
with changes recorded under Unreleased.
