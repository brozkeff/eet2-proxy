# Provoz za Apache na Debianu, Ubuntu a Linux Mintu

Apache ukončuje HTTPS a předává požadavky na lokální proxy. Klienti používají
HTTPS a hlavičku `Authorization: Bearer TOKEN`. Token chrání všechny koncové
body včetně `/healthz` a `/info`. Proxy musí být dostupná pouze přes loopback.

## Instalace služby

Vytvořte systémového uživatele a umístěte linuxový binární soubor do
`/usr/local/bin/eet2-wrapper` s oprávněním 755. Konfiguraci a tajné soubory
uložte mimo repozitář například do `/etc/eet2-wrapper`. Uživatel služby musí
mít právo je číst, ostatní uživatelé přístup mít nemusí.

```sh
sudo adduser --system --group --no-create-home eet2-wrapper
sudo install -m 755 eet2-wrapper-x86_64-unknown-linux-musl /usr/local/bin/eet2-wrapper
sudo install -d -o root -g eet2-wrapper -m 750 /etc/eet2-wrapper
sudo install -o root -g eet2-wrapper -m 640 config.toml /etc/eet2-wrapper/config.toml
```

Do konfigurace nastavte `listen = '127.0.0.1:8787'`, `pkcs12_path`,
`password_file` a `token_file`. Cesty mohou být absolutní nebo relativní
vůči adresáři konfigurace. Certifikát, heslo a soubor tokenů musí být čitelné
pro skupinu `eet2-wrapper`. Nastavte například vlastnictví `root:eet2-wrapper`
a režim 640.

Pro systemd nainstalujte [unit](../deploy/eet2-wrapper.service) a spusťte ji.

```sh
sudo install -m 644 deploy/eet2-wrapper.service /etc/systemd/system/eet2-wrapper.service
sudo systemctl daemon-reload
sudo systemctl enable --now eet2-wrapper
sudo systemctl status eet2-wrapper
```

Na systému se SysV init použijte místo toho
[init skript](../deploy/eet2-wrapper.init).

```sh
sudo install -m 755 deploy/eet2-wrapper.init /etc/init.d/eet2-wrapper
sudo update-rc.d eet2-wrapper defaults
sudo service eet2-wrapper start
sudo service eet2-wrapper status
```

## Tokeny a jejich výměna

Soubor tokenů obsahuje jeden token na řádku. Každý token má 32 až 512 znaků
ASCII z množiny písmen, číslic, `-` a `_`. Celý soubor smí mít nejvýše 16 KiB.
Tokeny vytvářejte generátorem náhodných čísel a předávejte klientům bezpečným
kanálem. Například `openssl rand -hex 32` vytvoří jeden token.

Při výměně připravte nový soubor ve stejném adresáři, zachovejte starý token
a přidejte nový na další řádek. Nastavte mu stejného vlastníka a oprávnění,
pak jej atomicky přejmenujte přes původní soubor. Po přechodu všech klientů
stejným postupem odeberte starý token. Proxy soubor načítá za běhu a změna
nevyžaduje restart. Prázdný, neplatný nebo nečitelný soubor odmítne přístup.
Nenechávejte soubor částečně přepsaný pomocí přesměrování do jeho původní cesty.

## Apache a HTTPS

V [příkladu konfigurace](../deploy/apache-eet2-wrapper.conf) nahraďte
`eet.example.cz` skutečným jménem a cesty k certifikátu platnými cestami.
Nainstalujte Apache a povolte moduly `ssl`, `proxy`, `proxy_http`, `headers`,
`alias` a `rewrite` pomocí `a2enmod`. Konfiguraci umístěte do
`/etc/apache2/sites-available/` a povolte pomocí `a2ensite`. Po každé změně
ověřte `apache2ctl configtest` a načtěte ji pomocí `service apache2 reload`.

Pro první získání certifikátu zprovozněte samostatný blok
`<VirtualHost *:80>` z příkladu. Blok pro port 443 přidejte, až existují
soubory certifikátu. Pro HTTP-01 s Certbotem vytvořte adresář a požádejte
o certifikát.

```sh
sudo install -d -m 755 /var/www/letsencrypt/.well-known/acme-challenge
sudo certbot certonly --webroot -w /var/www/letsencrypt -d eet.example.cz
```

Cesta pro ACME je vyňata z přesměrování a musí být veřejně dostupná i přes
firewall na portu 80. Po obnově certifikátu nechte Certbot znovu načíst
Apache pomocí skriptu v `/etc/letsencrypt/renewal-hooks/deploy/`, který
spustí `service apache2 reload`. Pokud má být služba dostupná pouze v LAN
a port 80 veřejně otevřít nechcete, použijte DNS-01 podle poskytovatele DNS
nebo certifikát od vlastní důvěryhodné CA. Klienti vždy používají jméno
odpovídající certifikátu a důvěřují jeho vydavateli.

Apache nastaví `X-Real-IP` podle přímého síťového spojení a odstraní hodnotu
zaslanou klientem. Pro volitelné omezení přidejte do konfigurace proxy například
`allowed_ips = ['192.0.2.0/24', '2001:db8::1']`. Uveďte skutečné adresy klientů
nebo jejich CIDR rozsahy. Při dalším reverzním proxy před Apache uvidí Apache
jeho adresu, proto je potřeba architekturu a důvěru nakonfigurovat samostatně.
Firewall jako UFW nastavte podle topologie sítě. Povolená IP adresa stále
potřebuje platný token. Po změně konfigurace proxy restartujte službu.

Bez `allowed_ips` proxy přijímá všechny platné adresy předané Apache.
Prázdný seznam `allowed_ips = []` přístup zakáže všem. Chybějící,
neplatná nebo nepovolená adresa vrátí HTTP 403. Chybějící či neplatný
token vrátí HTTP 401. Pokud správně formátovaný token nelze ověřit kvůli
chybě souboru s tokeny, proxy vrátí HTTP 503.

Port 8787 neotevírejte ve firewallu ani na směrovači. Důvěryhodnou součástí
nasazení je celý hostitel Apache a proxy. Místní procesy mohou kontaktovat
port 8787 přímo a poslat vlastní hlavičku s adresou.

## Ověření nasazení

Z klientského počítače zkuste přístup na `/healthz` přes HTTPS bez tokenu.
Z povolené adresy má server vrátit HTTP 401. Poté uložte jediný přidělený
token do souboru čitelného pouze uživatelem klienta a spusťte ověření
odpovědi aplikace.

```sh
uv run scripts/eet_client.py --url https://eet.example.cz \
  --config client.toml --token-file ./client-token --info
```

V `client.toml` nastavte stejné `environment` jako na serveru.
Klient potřebuje svůj token. Soubor se všemi tokeny, soukromý klíč pokladny
a jeho heslo zůstávají na serveru.

- [Apache jako reverzní proxy](https://httpd.apache.org/docs/2.4/howto/reverse_proxy.html)
- [Ověření domény u Let's Encrypt](https://letsencrypt.org/docs/challenge-types/)
