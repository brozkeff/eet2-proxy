"""Shared configuration and EET field validation."""

import re
from pathlib import Path

DEFAULT_CONFIG = Path.home() / ".config/eet2-wrapper/production/config.toml"


def config_path(config: Path, value: str | Path) -> Path:
    return config.parent / Path(value).expanduser()


def validate_eic(value: str) -> str:
    if not re.fullmatch(r"CZ[0-9]{8,10}", value):
        raise ValueError("EIČ must have the form CZ followed by 8–10 digits.")
    return value


def unit_id(value: str) -> int:
    if not re.fullmatch(r"[1-9][0-9]{0,8}", value):
        raise ValueError("DIS+ unit ID must be an integer from 1 to 999999999.")
    return int(value)
