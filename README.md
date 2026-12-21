# EET 2.0 proxy

EET 2.0 proxy propojuje existující pokladní nebo prodejní aplikaci s českou
elektronickou evidencí tržeb. Hodí se pro vlastní a starší pokladní systémy,
menší provozy a vývojáře, kteří už mají evidenci prodeje a potřebují k ní
doplnit odesílání do EET. Pokud aplikace nebo její integrační skript umí
odeslat požadavek HTTP, stačí předat údaje o tržbě jako JSON-RPC.

Proxy sestaví zprávu SOAP, podepíše ji pokladním certifikátem a odešle ji
Finanční správě. Při evidenci tržby ověří podpis potvrzení a vrátí výsledek
v JSONu, včetně potvrzovacího kódu POK, pokud jej EET přidělila. Cesty
k certifikátu a souboru s heslem se nastavují v konfiguraci proxy.

Evidence dokladů i rozhodnutí o opakování požadavku zůstávají v pokladní
aplikaci. Ta uloží tržbu před odesláním a výsledek přiřadí k původnímu
dokladu. Pokud se výsledek ztratí nebo proxy vrátí stav `unknown`, aplikace
může [opakovat odeslání se stejnými údaji](#volání-z-aplikace).

Proxy běží jako samostatný proces na počítači s pokladnou nebo na serveru
v privátní síti. Každá instance používá jeden pokladní certifikát a jedno
prostředí EET. Pro první integraci použijte [Playground](#první-ověření-v-playgroundu).
Formát zpráv a testovací certifikáty zveřejňuje
[Finanční správa](https://eet.gov.cz/cs/pro-vyvojare/dokumenty-ke-stazeni).

## Sestavení na Macu

Potřebujete Rust spravovaný přes `rustup` a nástroje Xcode Command Line Tools.
V kořeni repozitáře spusťte:

```sh
./scripts/check.sh
./scripts/build.sh native
```

Na Macu s čipem Apple vznikne soubor
`dist/aarch64-apple-darwin/eet2-wrapper`. Pro sestavení na všech třech
platformách doinstalujte Linux a Windows toolchainy:

```sh
brew install zig mingw-w64 binutils
cargo install --locked cargo-zigbuild --version 0.25.1
rustup target add x86_64-unknown-linux-musl x86_64-pc-windows-gnu
./scripts/build.sh all
```

Skript bere i samotný cílový triple. Binárky pro Linux a Windows uloží do
`dist/x86_64-unknown-linux-musl/` a `dist/x86_64-pc-windows-gnu/`.
Vývojovou binárku poznáte podle výstupu `eet2-wrapper --version`.

## Aktualizace binárky z GitHubu

Na macOS s čipem Apple a na Linuxu x86-64 lze binárku staženou z GitHubu
aktualizovat příkazem:

```sh
./eet2-wrapper update
```

Příkaz stáhne novější stabilní vydání a před výměnou ověří podepsaný doklad
o sestavení z tohoto repozitáře. GitHub CLI není potřeba. Pokud aktualizace
selže, původní binárka zůstane na místě. Příkaz potřebuje právo zápisu do
adresáře s binárkou. Po úspěšné výměně restartujte běžící službu.

Na Windows stáhněte novou verzi ze stránky
[vydání na GitHubu](https://github.com/brozkeff/eet2-proxy/releases/latest)
a po zastavení služby nahraďte soubor ručně.

## První ověření v Playgroundu

1. Na webu Finanční správy si stáhněte sadu pokladních certifikátů pro
   Playground. Pro příklad níže použijte soubor pro EIC `CZ00000019` a
   přiložený soubor s heslem.
2. Zkopírujte `config.example.toml` do `config.toml`, ponechte
   `environment = 'playground'` a doplňte cesty k oběma souborům. Relativní
   cesty se počítají od adresáře s konfigurací.
3. Spusťte proxy:

   ```sh
   ./dist/aarch64-apple-darwin/eet2-wrapper serve --config config.toml
   ```

4. Uložte požadavek do `request.json`. Do `dat_trzby` doplňte aktuální
   datum a čas s časovým posunem a pro další test zvolte nové `porad_cis`.

   ```json
   {
     "jsonrpc": "2.0",
     "id": 1,
     "method": "eet.verify",
     "params": {
       "data": {
         "eic_popl": "CZ00000019",
         "id_jednotky": 1,
         "id_pokl": "test",
         "porad_cis": "test-001",
         "dat_trzby": "2026-12-19T12:00:00+01:00",
         "celk_trzba": "100.00"
       }
     }
   }
   ```

5. Odešlete požadavek. Úspěšné ověření vrátí `status: "verified"` a
   `eet_code: 0`. Spuštěnou proxy můžete ověřit i přes `GET /healthz`.

   ```sh
   curl -H 'Content-Type: application/json' --data @request.json http://127.0.0.1:8787/rpc
   ```

Pro zkušební odeslání tržby zvolte `eet.submit`. Playground vrací zkušební
kód POK s koncovkou `-ff`.

## Volání z aplikace

Obě metody přijímají stejné parametry. Použijte řetězec nebo celé číslo
jako `id`. Částky zapisujte jako řetězce se dvěma desetinnými místy.
Volitelná pole v `data` jsou `eic_poverujiciho`, `povereni_vice_popl`,
`urceno_cerp_zuct` a `cerp_zuct`.

Python:

```python
from pathlib import Path
from urllib.request import Request, urlopen

request = Request(
    "http://127.0.0.1:8787/rpc",
    data=Path("request.json").read_bytes(),
    headers={"Content-Type": "application/json"},
)
with urlopen(request, timeout=15) as response:
    print(response.read().decode())
```

PHP:

```php
<?php
$context = stream_context_create(['http' => [
    'method' => 'POST',
    'header' => "Content-Type: application/json\r\n",
    'content' => file_get_contents('request.json'),
    'timeout' => 15,
]]);
echo file_get_contents('http://127.0.0.1:8787/rpc', false, $context);
```

Výsledek obsahuje `message_uuid` a stav `accepted`, `verified`, `rejected`,
`not_sent` nebo `unknown`. Podle odpovědi v něm najdete také `pok`,
`warnings`, `eet_code`, `eet_message`, `test` nebo
`upstream_transaction_id`. Při chybě volání hledejte objekt `error`.

Uložte tržbu v aplikaci před odesláním. Pokud odpověď ztratíte nebo dostanete
stav `unknown`, EET už mohla tržbu přijmout. Při opakování pošlete stejná
`data` a do `params` přidejte `"first_submission": false`. Proxy přidělí
nové UUID zprávy. Výchozí hodnota `first_submission` je `true`.

## Ostrý provoz

Nastavte `environment = 'production'` a použijte ostrý pokladní certifikát.
Jedna instance proxy obsluhuje jeden pokladní certifikát v jednom prostředí.
Konfiguraci a soubory s certifikátem, heslem a tokenem držte mimo repozitář
a obraz kontejneru.

Výchozí adresa je `127.0.0.1:8787`. Pro přístup z jiného počítače
použijte HTTPS přes Apache a spusťte proxy s volbou `--behind-proxy`.
Tento režim vyžaduje místní posluchač a soubor `token_file`. Klienti
posílají hlavičku `Authorization: Bearer` s jedním platným tokenem.
[Návod pro nasazení](docs/deployment.md) popisuje služby pro systemd a SysV,
nastavení Apache, omezení podle IP adres a výměnu tokenů bez restartu.

### Ověření a odeslání z příkazové řádky

Pomocné skripty spouštějte z kořene repozitáře přes `uv`. Výchozí
konfigurace je `~/.config/eet2-wrapper/production/config.toml`. Jinou
cestu nastavíte u obou skriptů pomocí `--config`. V konfiguraci nastavte
`environment = 'production'`, `pkcs12_path` na soubor pokladního
certifikátu a `password_file` na místní soubor s heslem. Adresář
chraňte oprávněními `700`, soubory oprávněními `600`.

```sh
uv run scripts/eet_setup.py
uv run scripts/eet_client.py --info
uv run scripts/eet_client.py --amount 0.01
```

První příkaz přečte EIČ z certifikátu a vyžádá si číslo evidenční
jednotky z DIS+. Číslo můžete předat jako `--unit ČÍSLO`. Obě hodnoty
uloží do tabulky `[client]` ve stejné konfiguraci. Cestu k certifikátu
a souboru s heslem můžete změnit volbami `--cert` a `--password-file`.
Pokud uvedete obě cesty, skript může také založit novou konfiguraci
pro produkci.

Druhý příkaz ověří spojení se spuštěnou proxy. Třetí pošle částku
0,01 Kč do EET v ověřovacím režimu (`eet.verify`). **Samotné
`--amount` tržbu nezaeviduje.** Úspěšná odpověď obsahuje
`status: "verified"`, `eet_code: 0` a `pok: null`.

Spuštěním bez parametrů otevřete interaktivní terminálové rozhraní.
Volba `--gui` otevře okno v Pythonu s Tkinterem. V obou rozhraních
volba Verify ověřuje a volba Submit eviduje tržbu.

Přidáním `--submit` přepnete na evidenci tržby (`eet.submit`).
Následující dvojici příkazů jsme ověřili v produkčním prostředí při
zkušebním provozu v prosinci 2026. Druhý příkaz spusťte až po
odpovědi `accepted` s POK. EET storno zaeviduje jako samostatný
záporný doklad s vlastním POK.

```sh
uv run scripts/eet_client.py --amount 0.01 --submit
uv run scripts/eet_client.py --amount=-0.01 --submit
```

Při stavu `unknown` si uložte výpis odeslaného požadavku. Každé
další spuštění klienta vytváří nový čas dokladu. Při opakování
požadavku přes JSON-RPC zachovejte původní `params.data` a nastavte
`params.first_submission` na `false`.

## Vydávání a licence

Projekt používá [EUPL-1.2](LICENSE). Změny v jednotlivých vydáních jsou
v souboru [CHANGELOG.md](CHANGELOG.md). Pracovní postup v
[release.yml](.github/workflows/release.yml) vyžaduje příznak
`RELEASE_ENABLED=true` a ruční spuštění nad odpovídajícím tagem.

- [Kryptografie a TLS](docs/decisions/0001%20Cryptography%20and%20TLS.md)
- [API a opakování požadavků](docs/decisions/0002%20API%20and%20Retries.md)
- [Sestavení a vydávání](docs/decisions/0003%20Builds%20and%20Releases.md)
- [Vzdálený přístup přes Apache](docs/decisions/0005%20Remote%20Access.md)
- [Pomocné klientské skripty](docs/decisions/0004%20Helper%20Clients.md)
