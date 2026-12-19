"""User-session routing through the Xperia card. Does not open audio streams."""

import json
import re
import subprocess as sp
import time


def need(ok, msg):
    if not ok:
        raise SystemExit(msg)


def pactl(*args):
    return sp.check_output(["pactl", *args], text=True, timeout=3).strip()


def card():
    cards = json.loads(pactl("-f", "json", "list", "cards"))
    found = [c for c in cards if c["name"].startswith("alsa_card.platform-sound")]
    need(len(found) == 1, "Xperia sound card unavailable")
    return found[0]


def value(item):
    return item["name"] if isinstance(item, dict) else item


def profile(item, target):
    current = value(item["active_profile"])
    need(
        re.fullmatch(
            r"HiFi \((Mic[123], (Speaker|Headphones)|(Speaker|Headphones), Mic[123])\)",
            current,
        ),
        "Select a built-in HiFi profile first",
    )
    name = re.sub("Mic[123]", "Mic" + str(target), current)
    need(name in item["profiles"], "Profile not found")
    return name


def select(item, name):
    pactl("set-card-profile", item["name"], name)
    for i in range(24):
        time.sleep(0.12)
        if value(card()["active_profile"]) == name and any(
            x["name"].startswith("alsa_input.platform-sound")
            for x in json.loads(pactl("-f", "json", "list", "sources"))
        ):
            time.sleep(0.25)
            return
    raise SystemExit("Profile change timed out")
