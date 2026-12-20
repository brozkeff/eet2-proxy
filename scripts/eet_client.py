# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Verify or submit EET receipts through a running eet2-wrapper."""

import argparse
import http.client
import json
import re
import sys
import tomllib
from dataclasses import dataclass
from datetime import UTC, datetime
from ipaddress import ip_address
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit
from uuid import uuid4

from eet_common import DEFAULT_CONFIG, config_path, unit_id, validate_eic


class ProxyError(ValueError):
    """The proxy could not provide a usable response."""


@dataclass
class Proxy:
    url: str
    token: str
    environment: str

    def request(self, path: str, payload: str | None = None) -> tuple[int, bytes]:
        url = urlsplit(self.url)
        host = url.hostname
        if (
            not host
            or url.username
            or url.password
            or url.path not in ("", "/")
            or url.query
            or url.fragment
        ):
            raise ValueError(
                "Use a proxy URL containing only the scheme, host and optional port."
            )
        if url.scheme == "https":
            connection = http.client.HTTPSConnection(host, url.port, timeout=15)
        elif url.scheme == "http" and (
            host == "localhost" or ip_address(host).is_loopback
        ):
            connection = http.client.HTTPConnection(host, url.port, timeout=15)
        else:
            raise ValueError("Use HTTPS when connecting to a non-loopback proxy.")

        headers = {}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        if payload is not None:
            headers["Content-Type"] = "application/json"

        try:
            connection.request(
                "POST" if payload is not None else "GET", path, payload, headers
            )
            response = connection.getresponse()
            body = response.read(128 * 1024 + 1)
            if len(body) > 128 * 1024:
                raise ProxyError("Proxy response exceeded 128 KiB.")
            return response.status, body
        except (OSError, http.client.HTTPException) as error:
            raise ProxyError(
                f"Cannot complete the request to {self.url}: {error}"
            ) from error
        finally:
            connection.close()

    def probe(self) -> str:
        status, body = self.request("/healthz")
        if status != 200 or body.strip() != b"ok":
            raise ProxyError(
                f"Unexpected /healthz response at {self.url} (HTTP {status})."
            )
        status, body = self.request("/info")
        if status == 404:
            return f"{self.url} · reachable · {self.environment} (local config; /info unavailable)"
        if status != 200:
            raise ProxyError(f"Unexpected /info response (HTTP {status}).")
        info = json_object(body)
        if info.get("name") != "eet2-wrapper" or not isinstance(
            info.get("version"), str
        ):
            raise ProxyError("Unexpected proxy identity from /info.")
        if info.get("environment") != self.environment:
            raise ProxyError("The running proxy's environment differs from the config.")
        return f"{self.url} · {info['name']} {info['version']} · {self.environment}"

    def send(self, fields: dict[str, str], submit: bool) -> tuple[str, bool]:
        data = sale_data(fields)
        request_id = str(uuid4())
        payload = json.dumps(
            {
                "jsonrpc": "2.0",
                "id": request_id,
                "method": "eet.submit" if submit else "eet.verify",
                "params": {"data": data},
            },
            indent=2,
        )
        try:
            status, body = self.request("/rpc", payload)
            if status != 200:
                raise ProxyError(f"Proxy returned HTTP {status}.")
            response = json_object(body)
            if response.get("id") != request_id or response.get("jsonrpc") != "2.0":
                raise ProxyError("Response did not match the JSON-RPC request.")
        except ProxyError as error:
            heading = (
                "Submission outcome unknown. Keep this request before retrying."
                if submit
                else "Verification failed."
            )
            return f"{heading}\n{error}\n\n{payload}", False

        result = response.get("result")
        if not isinstance(result, dict):
            result = {}
        outcome = result.get("status")
        success = (
            outcome == "accepted" and bool(result.get("pok"))
            if submit
            else outcome == "verified" and result.get("eet_code") == 0
        )
        output = json.dumps(response, indent=2, ensure_ascii=False)
        if submit:
            output = f"{output}\n\nSubmitted request data:\n{payload}"
        return output, success


def json_object(body: bytes) -> dict[str, Any]:
    try:
        value = json.loads(body)
    except (ValueError, UnicodeError) as error:
        raise ProxyError("Proxy response was not valid JSON.") from error
    if not isinstance(value, dict):
        raise ProxyError("Expected a JSON object from the proxy.")
    return value


def local_url(listen: str) -> str:
    host, sep, port = listen.rpartition(":")
    if not sep or not port.isdecimal():
        raise ValueError("Set a valid listen address or supply --url.")
    host = ip_address(host.strip("[]"))
    if host.is_unspecified:
        host = ip_address("::1" if host.version == 6 else "127.0.0.1")
    return f"http://[{host}]:{port}" if host.version == 6 else f"http://{host}:{port}"


FIELDS = {
    "eic_popl": "Taxpayer EIČ",
    "id_jednotky": "DIS+ unit ID",
    "id_pokl": "Register ID",
    "porad_cis": "Receipt number (blank for automatic)",
    "celk_trzba": "Amount in CZK",
}


def sale_data(fields: dict[str, str]) -> dict[str, str | int]:
    amount = fields["celk_trzba"].strip().replace(",", ".")
    if (
        not re.fullmatch(r"-?(?:0|[1-9][0-9]{0,7})\.[0-9]{2}", amount)
        or amount == "-0.00"
    ):
        raise ValueError("Enter an amount with two decimals, e.g. 0.01 or -0.01.")
    register = fields["id_pokl"]
    receipt = fields["porad_cis"] or f"test-{uuid4().hex[:20]}"
    if not re.fullmatch(r"[a-zA-Z0-9.,:;/#_ -]{1,20}", register):
        raise ValueError("Enter a valid register ID of up to 20 characters.")
    if not re.fullmatch(r"[a-zA-Z0-9.,:;/#_ -]{1,25}", receipt):
        raise ValueError("Enter a valid receipt number of up to 25 characters.")
    return {
        "eic_popl": validate_eic(fields["eic_popl"]),
        "id_jednotky": unit_id(fields["id_jednotky"]),
        "id_pokl": register,
        "porad_cis": receipt,
        "dat_trzby": datetime.now(UTC).isoformat(timespec="seconds"),
        "celk_trzba": amount,
    }


def terminal(proxy: Proxy, fields: dict[str, str]) -> bool:
    defaults = fields.copy()
    success = True
    while True:
        action = input("\n[V]erify, [s]ubmit or [q]uit? ").strip().lower()
        if action in ("q", ""):
            return success
        if action not in ("v", "s"):
            continue
        for key, label in FIELDS.items():
            previous = defaults[key]
            prompt = f"{label} [{previous}]" if previous else label
            fields[key] = input(f"{prompt}: ").strip() or previous
        if (
            action == "s"
            and input(
                f"Submit {fields['celk_trzba']} CZK to {proxy.environment}? [y/N] "
            ).lower()
            != "y"
        ):
            continue
        try:
            output, success = proxy.send(fields, action == "s")
            print(output)
        except ValueError as error:
            print(error, file=sys.stderr)


def gui(proxy: Proxy, fields: dict[str, str], info: str) -> None:
    try:
        import tkinter as tk
        from tkinter import messagebox, ttk
    except ImportError as error:
        raise ValueError(
            "Tkinter is unavailable. Use a Python installation with Tcl/Tk."
        ) from error
    from concurrent.futures import ThreadPoolExecutor

    try:
        root = tk.Tk()
    except tk.TclError as error:
        raise ValueError(f"Cannot open the Tk window: {error}") from error
    root.title("EET 2.0")
    root.columnconfigure(1, weight=1)
    ttk.Label(root, text=info, padding=8).grid(row=0, columnspan=2, sticky="w")
    values = {}
    for row, (key, label) in enumerate(FIELDS.items(), start=1):
        ttk.Label(root, text=label).grid(row=row, column=0, padx=8, pady=3, sticky="w")
        values[key] = tk.StringVar(value=fields[key])
        ttk.Entry(root, textvariable=values[key]).grid(
            row=row, column=1, padx=8, sticky="ew"
        )

    controls = ttk.Frame(root, padding=8)
    controls.grid(row=6, columnspan=2, sticky="w")
    output = tk.Text(root, width=76, height=18, state="disabled", wrap="word")
    output.grid(row=7, columnspan=2, padx=8, pady=8, sticky="nsew")
    root.rowconfigure(7, weight=1)

    with ThreadPoolExecutor(max_workers=1) as executor:

        def show(text: str) -> None:
            output.configure(state="normal")
            output.delete("1.0", "end")
            output.insert("1.0", text)
            output.configure(state="disabled")

        def send(submit: bool) -> None:
            current = {key: value.get().strip() for key, value in values.items()}
            if submit and not messagebox.askyesno(
                "Submit receipt",
                f"Submit {current['celk_trzba']} CZK to {proxy.environment}?",
                parent=root,
            ):
                return
            verify_button.configure(state="disabled")
            submit_button.configure(state="disabled")
            show("Waiting for the proxy…")
            job = executor.submit(proxy.send, current, submit)

            def complete() -> None:
                if not job.done():
                    root.after(100, complete)
                    return
                try:
                    show(job.result()[0])
                except ValueError as error:
                    show(str(error))
                finally:
                    verify_button.configure(state="normal")
                    submit_button.configure(state="normal")
                    root.protocol("WM_DELETE_WINDOW", root.destroy)

            root.protocol("WM_DELETE_WINDOW", lambda: None)
            complete()

        verify_button = ttk.Button(controls, text="Verify", command=lambda: send(False))
        submit_button = ttk.Button(controls, text="Submit", command=lambda: send(True))
        verify_button.pack(side="left")
        submit_button.pack(side="left", padx=8)
        root.mainloop()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=DEFAULT_CONFIG)
    parser.add_argument("--url", help="Override the proxy address.")
    parser.add_argument(
        "--token-file",
        type=Path,
        help="Override the file containing the client's bearer token.",
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--amount",
        help="Verify an amount in CZK unless --submit is supplied, e.g. --amount=0.01.",
    )
    mode.add_argument("--gui", action="store_true", help="Open the Tkinter client.")
    mode.add_argument("--info", action="store_true", help="Probe the proxy and exit.")
    parser.add_argument(
        "--submit",
        action="store_true",
        help="Register the receipt supplied with --amount.",
    )
    parser.add_argument("--eic", help="Override the taxpayer EIČ.")
    parser.add_argument("--unit", help="Override the DIS+ unit ID.")
    parser.add_argument("--register", help="Override the register ID.")
    parser.add_argument("--receipt", help="Use this receipt number.")
    args = parser.parse_args()
    if args.submit and args.amount is None:
        parser.error("--submit requires --amount.")

    try:
        config = args.config.expanduser()
        with config.open("rb") as file:
            settings = tomllib.load(file)
        token_path = args.token_file
        if token_path is None and (configured := settings.get("token_file")):
            token_path = config_path(config, configured)
        token = (
            token_path.expanduser().read_text(encoding="utf-8").removesuffix("\n")
            if token_path
            else ""
        )
        if token_path and not re.fullmatch(r"[A-Za-z0-9_-]{32,512}", token):
            raise ValueError(
                "Use --token-file with a file containing exactly one bearer token."
            )
        proxy = Proxy(
            args.url or local_url(settings.get("listen", "127.0.0.1:8787")),
            token,
            settings.get("environment", "playground"),
        )
        info = proxy.probe()
        print(info, file=sys.stderr)
        if args.info:
            return 0
        client = settings.get("client", {})
        fields = {
            "eic_popl": args.eic or str(client.get("eic_popl", "")),
            "id_jednotky": args.unit or str(client.get("id_jednotky", "")),
            "id_pokl": args.register or str(client.get("id_pokl", "wrapper-test")),
            "porad_cis": args.receipt or "",
            "celk_trzba": "0.01" if args.amount is None else args.amount,
        }
        if args.gui:
            gui(proxy, fields, info)
            return 0
        if args.amount is None:
            if not sys.stdin.isatty():
                parser.error("Use --amount for a non-interactive request.")
            return 0 if terminal(proxy, fields) else 1
        output, success = proxy.send(fields, args.submit)
        print(output)
        return 0 if success else 1
    except (ValueError, OSError, EOFError) as error:
        print(error, file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
