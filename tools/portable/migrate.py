#!/usr/bin/env python3
"""Offline v0.2 settings migration. No credential-store or environment-value access."""
from __future__ import annotations

import argparse
import ipaddress
import json
import math
import os
from pathlib import Path
import re
import sys
import tomllib
from urllib.parse import unquote, urlsplit, urlunsplit

MAX_BYTES = 2 * 1024 * 1024
ENV_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]{0,127}\Z")
PROFILE_NAME = re.compile(r"[A-Za-z0-9_-]{1,64}\Z")
HEADER = re.compile(r"[!#$%&'*+.^_`|~0-9A-Za-z-]+\Z")
SECRET_TEXT = re.compile(
    r"(?i)(?:\bsk-[A-Za-z0-9_.*-]{6,}|\bBearer\s+\S+|"
    r"\bgh[pousr]_[A-Za-z0-9_]{8,}|\bgithub_pat_[A-Za-z0-9_]+|"
    r"-----BEGIN[^\r\n]*PRIVATE KEY-----|\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+\.)"
)
SECRET_FIELDS = {"key", "apikey", "token", "accesstoken", "refreshtoken", "password", "passwd", "secret", "clientsecret", "authorization", "cookie", "credential", "credentials", "speechkey", "livekey", "privatekey"}
EFFORTS = {"", "none", "minimal", "low", "medium", "high", "xhigh", "max"}
FORMATS = {"responses": "responses", "chat_completions": "chat", "chat/completions": "chat", "chat": "chat", "messages": "messages", "anthropic": "messages", "generate_content": "generate_content", "generateContent": "generate_content", "gemini": "generate_content"}
SHARED = {
    "app": {"language": str, "proxy": str}, "memory": {"keep_days": int},
    "hotkeys": {"toggle": str, "confirm": str, "talk": str}, "audio": {"microphone": str},
    "mouse": {"size": int, "rest_s": float, "speed": str, "still_ms": int, "patience_ms": int, "stroke_ms": int},
    "keyboard": {"letter_ms": int},
    "model": {"session": bool, "quick": bool, "film": bool, "max_parallel": int, "hedge_ms": int},
    "screen": {"stop_button": bool, "fps": int, "jpeg_quality": int, "quiet_ms": int, "first_change_ms": int, "max_settle_ms": int},
    "session": {"ask_first": bool, "away_s": int, "task_clear_s": int, "go_on_s": float, "wait_screen_s": int},
    "budget": {"daily_usd": float, "total_usd": float},
    "log": {"dir": str, "text": bool, "thoughts": bool, "keep_days": int, "max_total_mb": int},
}
PROVIDER_OPTIONS = {"auth": str, "model": str, "effort": str, "think": str, "tier": str, "small_height": int, "halves": bool, "show_press": bool, "second_look": bool, "ahead": bool, "twice": bool, "plain_after_ms": int, "keep_tokens": int, "url": str, "key_env": str, "price": dict}
LIVE_OPTIONS = {"model": str, "watch": bool, "decide": str, "gate": float, "deepseek_gate": float, "act_gate": float, "open_apps": bool, "open_gate": float, "ask_every_ms": int, "pause_ms": int, "open_task": bool, "task_talk_s": int, "task_quiet_s": int, "url": str, "key_env": str}
SPEECH_OPTIONS = {"model": str, "url": str, "key_env": str, "languages": list, "keywords": list, "usd_per_hour": float, "streaming_model": str, "streaming_delay": str, "streaming_usd_per_hour": float}


class MigrationError(Exception):
    """Only fixed diagnostic codes may leave the migration boundary."""


def fail(code: str) -> None:
    raise MigrationError(code)


def secret_field(key: str) -> bool:
    normalized = re.sub(r"[^a-z0-9]", "", key.lower())
    return normalized in SECRET_FIELDS or normalized.endswith(("apikey", "token", "password", "passwd", "secret", "privatekey", "credential"))


def table(value: object) -> dict:
    if not isinstance(value, dict):
        fail("invalid_table")
    return value


def reference(value: object) -> str:
    if not isinstance(value, str) or not ENV_NAME.fullmatch(value) or value.lower().startswith("sk"):
        fail("invalid_key_reference")
    return value


def near(host: str) -> bool:
    if host.lower() == "localhost":
        return True
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        return False
    return ip.is_loopback or any(ip in ipaddress.ip_network(n) for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16") if ip.version == 4) or (ip.version == 6 and ip in ipaddress.ip_network("fc00::/7"))


def address(value: object, *, proxy: bool = False) -> str:
    if not isinstance(value, str):
        fail("invalid_address")
    value = value.strip()
    if proxy and value in {"", "none"}:
        return value
    if proxy and "://" not in value:
        value = "http://" + value
    try:
        parsed = urlsplit(value)
        host, _port = parsed.hostname, parsed.port
    except ValueError:
        fail("invalid_address")
    decoded = unquote(unquote(value))
    if not host or any(c.isspace() or ord(c) < 32 for c in decoded) or "\\" in value:
        fail("invalid_address")
    if parsed.username is not None or parsed.password is not None or parsed.fragment:
        fail("credential_bearing_address")
    # Strict offline import: query strings can carry arbitrary gateway credentials.
    # The user can re-enter any non-secret query option after reviewing it in the new application.
    if parsed.query or SECRET_TEXT.search(decoded):
        fail("credential_bearing_address")
    if proxy:
        if parsed.scheme != "http" or parsed.path not in {"", "/"}:
            fail("invalid_proxy")
    elif parsed.scheme not in {"https", "wss", "http", "ws"} or (parsed.scheme in {"http", "ws"} and not near(host)):
        fail("insecure_or_invalid_address")
    return value.rstrip("/")


def reject_secrets(value: object, key: str = "") -> None:
    normalized = re.sub(r"[^a-z0-9]", "", key.lower())
    if secret_field(key):
        fail("inline_credentials_rejected")
    if isinstance(value, dict):
        for name, child in value.items():
            if not isinstance(name, str) or SECRET_TEXT.search(name):
                fail("inline_credentials_rejected")
            reject_secrets(child, name)
    elif isinstance(value, list):
        for child in value:
            reject_secrets(child, key)
    elif isinstance(value, str):
        if SECRET_TEXT.search(unquote(unquote(value))):
            fail("inline_credentials_rejected")
        if normalized in {"keyenv"}:
            reference(value)
        if normalized == "auth" and value not in {"api_key", "chatgpt"}:
            fail("inline_credentials_rejected")
        if normalized in {"url", "address", "baseurl", "apiurl", "speechurl", "liveurl", "proxy"} or "://" in value:
            address(value, proxy=normalized == "proxy")
    elif isinstance(value, float) and not math.isfinite(value):
        fail("non_finite_number")


def selected(source: dict, rules: dict) -> dict:
    result = {}
    for key, kind in rules.items():
        if key not in source:
            continue
        value = source[key]
        good = type(value) is kind or (kind is float and type(value) in {int, float})
        if not good:
            fail("invalid_field_type")
        if kind in {int, float} and value < 0:
            fail("invalid_numeric_range")
        if key in {"effort", "think"} and value not in EFFORTS:
            fail("invalid_reasoning_effort")
        if key == "auth" and value not in {"api_key", "chatgpt"}:
            fail("inline_credentials_rejected")
        if key == "price":
            value = selected(value, {k: float for k in ("input", "cached", "written", "output")})
        if kind is list and not all(isinstance(v, str) for v in value):
            fail("invalid_field_type")
        result[key] = value
    return result


def old_provider(name: str, lines: dict) -> dict:
    selected(lines, PROVIDER_OPTIONS)
    for key in ("api", "endpoint", "live", "transcribe", "key_header"):
        if key in lines and not isinstance(lines[key], str):
            fail("invalid_field_type")
    if "websocket" in lines and type(lines["websocket"]) is not bool:
        fail("invalid_field_type")
    if "max_output_tokens" in lines and (type(lines["max_output_tokens"]) is not int or not 1 <= lines["max_output_tokens"] <= 4294967295):
        fail("invalid_numeric_range")
    api = lines.get("api", name if name in {"openai", "deepseek"} else "openai")
    if api not in {"openai", "deepseek"}:
        fail("unsupported_legacy_provider")
    defaults = {"api": api, "auth": "api_key", "url": "https://api.openai.com/v1" if api == "openai" else "https://api.deepseek.com", "key_env": "OPENAI_API_KEY" if api == "openai" else "DEEPSEEK_API_KEY", "model": "gpt-6.1-terra" if api == "openai" else "deepseek-flash", "effort": "none", "think": "medium" if api == "openai" else "high", "live": "", "transcribe": api, "second_look": api == "deepseek"}
    defaults.update(lines)
    address(defaults["url"])
    reference(defaults["key_env"])
    return defaults


def base_for_native(url: str) -> str:
    parsed = urlsplit(address(url))
    path = parsed.path.rstrip("/")
    for suffix in ("/v1/tools/asr", "/tools/asr", "/audio/transcriptions", "/models"):
        if path.endswith(suffix):
            path = path[:-len(suffix)]
            break
    if parsed.hostname == "api.deepseek.com" and path == "/v1":
        path = ""
    return urlunsplit((parsed.scheme, parsed.netloc, path, "", ""))


def migrate(source: dict) -> tuple[dict, list[str]]:
    reject_secrets(source)
    if "service" in source or "hear" in source:
        fail("source_is_not_legacy_v02")
    target = {section: selected(table(source[section]), fields) for section, fields in SHARED.items() if section in source}
    warnings = ["credential_references_not_verified", "inference_and_speech_not_tested"]
    providers = table(source.get("provider", {}))
    active_name = table(source.get("model", {})).get("provider", "openai")
    if not isinstance(active_name, str) or not PROFILE_NAME.fullmatch(active_name):
        fail("invalid_provider_name")
    active = old_provider(active_name, table(providers.get(active_name, {})))
    if active_name not in providers and active_name not in {"openai", "deepseek"}:
        fail("active_provider_missing")
    target.setdefault("model", {})
    target["provider"] = {}
    services = target["service"] = {}

    def service_id(name: str) -> str:
        root = re.sub(r"[^A-Za-z0-9_]", "_", name)
        candidate, n = root or "imported", 2
        while candidate in services:
            candidate, n = f"{root}_{n}", n + 1
        return candidate

    for name, raw in providers.items():
        if not PROFILE_NAME.fullmatch(name):
            fail("invalid_provider_name")
        raw = table(raw)
        provider = old_provider(name, raw)
        official = name in {"openai", "deepseek"} and provider["url"].rstrip("/") == ("https://api.openai.com/v1" if name == "openai" else "https://api.deepseek.com")
        if official:
            target["provider"][name] = selected(raw, PROVIDER_OPTIONS)
            # v0.3 exposes speed as a preset. Avoid locking its individual
            # switches to the old default values after a UI speed change.
            if provider["api"] == "deepseek":
                selected_options = target["provider"][name]
                triplet = tuple(selected_options.get(k) for k in ("ahead", "twice", "plain_after_ms"))
                if triplet in ((True, True, 4000), (False, False, 0)):
                    selected_options["speed"] = "fast" if triplet[0] else "normal"
                    for k in ("ahead", "twice", "plain_after_ms"):
                        selected_options.pop(k)
            if "endpoint" in raw:
                if raw["endpoint"] not in FORMATS:
                    fail("unsupported_work_protocol")
                target["provider"][name]["format"] = FORMATS[raw["endpoint"]]
            for key in ("key_header", "max_output_tokens"):
                if key in raw and raw[key] != "":
                    target["provider"][name][key] = raw[key]
            continue
        if provider.get("auth") != "api_key":
            fail("custom_chatgpt_auth_not_supported")
        sid = service_id(name)
        endpoint = provider.get("endpoint", "responses")
        if endpoint not in FORMATS:
            fail("unsupported_work_protocol")
        own = {"name": name, "url": provider["url"], "key_env": provider["key_env"], "model": provider["model"], "format": FORMATS[endpoint], "effort": provider["effort"]}
        for key in ("key_header", "max_output_tokens"):
            if key in raw and raw[key] != "":
                own[key] = raw[key]
        if own.get("max_output_tokens") == 0:
            fail("invalid_numeric_range")
        if "key_header" in own and (not HEADER.fullmatch(own["key_header"]) or own["key_header"].lower() in {"host", "content-type", "content-length", "connection", "transfer-encoding", "cookie", "set-cookie"}):
            fail("invalid_key_header")
        services[sid] = own
        tune = selected(raw, {k: v for k, v in PROVIDER_OPTIONS.items() if k not in {"url", "key_env", "model", "effort"}})
        tune.update({"api": "custom", "service": sid, "auth": "api_key", "think": provider["think"], "second_look": provider["second_look"], "red_cross": False, "speed": "normal"})
        if tune.get("twice") is False:
            tune.pop("twice")  # normal mode already keeps a single request
        # Preserve the inherited v0.2 image size and history budget. Without
        # them a Responses relay may suddenly get the full desktop per turn.
        tune.setdefault("small_height", 600 if provider["api"] == "openai" else 0)
        tune.setdefault("keep_tokens", 32_000 if provider["api"] == "openai" else 48_000)
        target["provider"]["custom" if name == active_name else name] = tune
        if name == active_name:
            target["model"]["provider"] = "custom"
    target["model"].setdefault("provider", active_name)

    live = selected(table(source.get("live", {})), LIVE_OPTIONS)
    if live:
        target["live"] = live
    old_live = active.get("live", "")
    if not isinstance(old_live, str):
        fail("invalid_field_type")
    always = bool(old_live)
    live_mode = bool(old_live and old_live.lower() not in {"transcribe", "deepseek"})
    if live_mode:
        home = active if active["api"] == "openai" else old_provider("openai", table(providers.get("openai", {})))
        target.setdefault("live", {}).update({"model": old_live, "url": live.get("url", home["url"]), "key_env": live.get("key_env", home["key_env"])})

    transcribe = table(source.get("transcribe", {}))
    speech = {}
    for slot, raw in transcribe.items():
        if slot not in {"openai", "deepseek"}:
            fail("unsupported_legacy_speech_slot")
        home = active if active["api"] == slot else old_provider(slot, table(providers.get(slot, {})))
        one = {"model": "asr" if slot == "deepseek" else "gpt-transcribe", "url": home["url"], "key_env": home["key_env"], **selected(table(raw), SPEECH_OPTIONS)}
        one["url"] = address(one["url"])
        reference(one["key_env"])
        speech[slot] = one
    chosen = "" if live_mode else active.get("transcribe", active["api"])
    if chosen not in {"", "openai", "deepseek"}:
        fail("unsupported_legacy_speech_slot")
    if chosen and chosen not in speech:
        home = active if active["api"] == chosen else old_provider(chosen, table(providers.get(chosen, {})))
        speech[chosen] = {"model": "asr" if chosen == "deepseek" else "gpt-transcribe", "url": home["url"], "key_env": home["key_env"]}
    # A known cloud reference takes precedence over a previously selected local backup.
    cloud_deepseek = next((slot for slot, s in speech.items() if urlsplit(s["url"]).hostname == "api.deepseek.com"), None)
    if cloud_deepseek is None and "deepseek" in providers and "key_env" in table(providers["deepseek"]):
        p = old_provider("deepseek", providers["deepseek"])
        if urlsplit(p["url"]).hostname == "api.deepseek.com":
            speech["deepseek"] = {"model": "asr", "url": p["url"], "key_env": p["key_env"]}
            cloud_deepseek = "deepseek"
    if chosen and cloud_deepseek is not None:
        if chosen != cloud_deepseek:
            warnings.append("deepseek_cloud_reference_preferred")
        chosen = cloud_deepseek
    target["transcribe"] = {}
    chosen_by = "none"
    for slot, one in speech.items():
        url = one["url"]
        host = urlsplit(url).hostname or ""
        local = near(host)
        native = host == "api.deepseek.com" or urlsplit(url).path.rstrip("/").endswith("/tools/asr")
        if slot == chosen and native and not local and host == "api.deepseek.com":
            kept = dict(one, model="asr", url=base_for_native(url), streaming_model="")
            target["transcribe"]["deepseek"] = kept
            chosen_by = "deepseek"
        else:
            sid = service_id("speech_" + slot)
            services[sid] = {"name": "Imported speech backup" if local or slot != chosen else "Imported cloud speech", "url": url, "key_env": one["key_env"], "speech_model": "asr" if native else one["model"], "speech_protocol": "form", "backup": local or slot != chosen}
            if slot == chosen and not local:
                target["transcribe"]["custom"] = {"service": sid, **{k: v for k, v in one.items() if k in {"languages", "keywords", "usd_per_hour", "streaming_delay", "streaming_usd_per_hour"}}, "streaming_model": ""}
                chosen_by = "custom"
            if local:
                warnings.append("local_backup_preserved_inactive")
    if chosen and chosen_by == "none":
        warnings.append("no_cloud_speech_selected")
    target["hear"] = {"by": chosen_by, "always": always if chosen_by != "none" else False}
    if live_mode:
        target["hear"] = {"by": "openai", "always": True}
    return validate_target(target), list(dict.fromkeys(warnings))


def validate_target(target: dict) -> dict:
    origins = {}
    def destination(value: dict) -> None:
        if "url" in value and "key_env" in value:
            reference(value["key_env"])
            parsed = urlsplit(address(value["url"]))
            scheme = {"ws": "http", "wss": "https"}.get(parsed.scheme, parsed.scheme)
            origin = (scheme, parsed.hostname, parsed.port or (443 if scheme == "https" else 80))
            previous = origins.setdefault(value["key_env"].lower(), origin)
            if previous != origin:
                fail("shared_key_reference_across_origins")
        for child in value.values():
            if isinstance(child, dict):
                destination(child)
    destination(target)
    for own in target.get("service", {}).values():
        reference(own["key_env"])
        if "key_header" in own and (not isinstance(own["key_header"], str) or not HEADER.fullmatch(own["key_header"]) or own["key_header"].lower() in {"host", "content-type", "content-length", "connection", "transfer-encoding", "cookie", "set-cookie"}):
            fail("invalid_key_header")
    reject_secrets(target)
    return target


def toml_value(value: object) -> str:
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if type(value) is bool:
        return "true" if value else "false"
    if type(value) in {int, float}:
        return str(value)
    if isinstance(value, list):
        return "[" + ", ".join(toml_value(v) for v in value) + "]"
    fail("unsupported_output_type")


def render(target: dict) -> str:
    lines = ["# Imported offline from SayHand v0.2. Credential references only.", "# Local speech backups remain inactive until explicitly selected.", ""]
    def section(path: list[str], values: dict) -> None:
        leaves = [(k, v) for k, v in values.items() if not isinstance(v, dict)]
        children = [(k, v) for k, v in values.items() if isinstance(v, dict)]
        if leaves:
            lines.append("[" + ".".join(json.dumps(k, ensure_ascii=False) for k in path) + "]")
            lines.extend(f"{json.dumps(k)} = {toml_value(v)}" for k, v in leaves)
            lines.append("")
        for key, child in children:
            section(path + [key], child)
    for name, values in target.items():
        section([name], values)
    text = "\n".join(lines)
    if tomllib.loads(text) != target:
        # Empty tables are intentionally absent in TOML; compare after removing them.
        def compact(value: dict) -> dict:
            result = {}
            for key, child in value.items():
                if isinstance(child, dict):
                    child = compact(child)
                    if not child:
                        continue
                result[key] = child
            return result
        if compact(tomllib.loads(text)) != compact(target):
            fail("output_round_trip_failed")
    return text


def field_names(target: dict) -> list[str]:
    fields = set()
    def walk(value: dict, path: list[str]) -> None:
        for key, child in value.items():
            label = "<id>" if len(path) == 1 and path[0] in {"provider", "service"} else key
            if isinstance(child, dict):
                walk(child, path + [label])
            else:
                fields.add(".".join(path + [label]))
    walk(target, [])
    return sorted(fields)


class SafeParser(argparse.ArgumentParser):
    def error(self, message: str) -> None:
        fail("invalid_arguments")


def main(argv: list[str] | None = None) -> int:
    parser = SafeParser(prog="migrate.py", description="Offline v0.2-to-v0.3 settings migration; preview prints field names only.")
    parser.add_argument("source", type=Path, help="v0.2 settings.toml; credentials are never read from other files")
    parser.add_argument("--output", type=Path, help="create a new v0.3 settings file; an existing target is always refused")
    try:
        args = parser.parse_args(argv)
        if args.source.suffix.lower() != ".toml" or args.source.is_symlink():
            fail("source_must_be_a_regular_toml_file")
        if args.source.stat().st_size > MAX_BYTES:
            fail("input_too_large")
        with args.source.open("rb") as origin:
            data = origin.read(MAX_BYTES + 1)
        if len(data) > MAX_BYTES:
            fail("input_too_large")
        raw = data.decode("utf-8-sig")
        if SECRET_TEXT.search(unquote(unquote(raw))):
            fail("inline_credentials_rejected")
        for line in raw.splitlines():
            assignment = re.match(r"\s*(?:#\s*)?[\"']?([A-Za-z_][\w-]*)[\"']?\s*=", line)
            if assignment and secret_field(assignment.group(1)):
                fail("inline_credentials_rejected")
        source = tomllib.loads(raw)
        target, warnings = migrate(source)
        text = render(target)
        if args.output is not None:
            if args.output.exists() or args.output.is_symlink():
                fail("output_already_exists")
            if not args.output.parent.is_dir():
                fail("output_parent_missing")
            # Exclusive creation protects the original and a concurrently created destination.
            descriptor = os.open(args.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            with os.fdopen(descriptor, "w", encoding="utf-8", newline="\n") as destination:
                destination.write(text)
                destination.flush()
                os.fsync(destination.fileno())
        print(json.dumps({"ok": True, "created": args.output is not None, "fields": field_names(target), "warnings": warnings}, ensure_ascii=False))
        return 0
    except MigrationError as error:
        code = str(error)
    except (OSError, UnicodeError, tomllib.TOMLDecodeError, TypeError, ValueError, OverflowError):
        code = "input_or_output_unavailable_or_invalid"
    print(json.dumps({"ok": False, "error": code}), file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
