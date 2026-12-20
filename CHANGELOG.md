# Přehled změn

Změny zapisujeme podle [Keep a Changelog](https://keepachangelog.com/cs/1.1.0/).
Vydání číslujeme podle [SemVer](https://semver.org/lang/cs/).

## [Unreleased]

## [0.1.0]

### Přidáno

- Místní proxy pro odesílání a ověřování tržeb EET 2.0 přes JSON-RPC.
- Pomocné skripty pro načtení EIČ z certifikátu a ověření či odeslání
  tržby z příkazové řádky, terminálu nebo grafického rozhraní.
  [Rozhodnutí o pomocných klientech](docs/decisions/0004%20Helper%20Clients.md).
- Koncový bod `/info` s verzí proxy a aktivním prostředím EET.
- Import pokladních certifikátů PKCS#12 a ověřování podpisů potvrzení EET.
- Sestavení pro macOS na Apple Silicon, Linux x86-64 a Windows x86-64.
- Česká příručka, záznamy o architektuře a příprava automatizovaných sestavení.
