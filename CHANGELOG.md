# Přehled změn

Změny zapisujeme podle [Keep a Changelog](https://keepachangelog.com/cs/1.1.0/).
Vydání číslujeme podle [SemVer](https://semver.org/lang/cs/).

## [Unreleased]

## [0.3.0] - 2026-12-21

### Přidáno

- Vydání na GitHubu přikládají ke každé binárce podepsaný doklad o sestavení
  ve formátu Sigstore.
- Příkaz `eet2-wrapper update` aktualizuje binárku z GitHubu na macOS s čipem
  Apple a na Linuxu x86-64. Před výměnou ověřuje podepsaný doklad o sestavení
  bez závislosti na GitHub CLI.
- Při přerušeném stahování aktualizace zůstane funkční původní binárka
  a neúplný soubor se odstraní.

[Vydání a binární soubory](https://github.com/brozkeff/eet2-proxy/releases/tag/v0.3.0)
· [Úplný přehled změn](https://github.com/brozkeff/eet2-proxy/compare/v0.2.0...v0.3.0)

## [0.2.0] - 2026-12-20

### Přidáno

- Apache obsluhuje HTTPS pro klienty v místní síti i přes internet.
  Režim `--behind-proxy` vyžaduje adresu loopback a platný bearer token
  u všech koncových bodů.
- Volitelný seznam `allowed_ips` podporuje adresy IPv4 a IPv6 a rozsahy
  CIDR. Apache přepisuje hlavičku `X-Real-IP` adresou přímého spojení.
- Soubor `token_file` podporuje více současně platných tokenů a jejich
  výměnu nebo odvolání bez restartu.
- Pomocný klient přijímá vlastní soubor s tokenem přes `--token-file`.
- Přidány příklady nasazení s Apache a HTTPS, služby pro systemd a SysV init
  a návod pro Debian, Ubuntu a Linux Mint.
  [Návod k nasazení](docs/deployment.md).
  [Rozhodnutí o vzdáleném přístupu](docs/decisions/0005%20Remote%20Access.md).

### Změněno

- Při nastaveném `token_file` vyžadují bearer token i `/healthz` a `/info`.
- Běžná CI spouští kontroly pouze na Ubuntu. Sestavení pro všechny platformy
  probíhají při ručním vydání a binární soubor pro Windows se před zveřejněním
  spustí na Windows.

[Vydání a binární soubory](https://github.com/brozkeff/eet2-proxy/releases/tag/v0.2.0)
· [Úplný přehled změn](https://github.com/brozkeff/eet2-proxy/compare/v0.1.1...v0.2.0)

## [0.1.1] - 2026-12-20

### Změněno

- Aktualizován import pokladních certifikátů na `p12-keystore` 0.4.3.
- Aktualizován parser konfigurace na `toml` 1.2.3.
- Sjednocena závislost na `base64` ve verzi 0.23.1.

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
