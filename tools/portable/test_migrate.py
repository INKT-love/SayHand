"""Synthetic settings only. Never load installed settings, environment values or key stores."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import tomllib
import unittest
import subprocess
import sys
from unittest import mock

SPEC = importlib.util.spec_from_file_location("portable_migrate", Path(__file__).with_name("migrate.py"))
migration = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(migration)


def legacy(always=True):
    return {
        "app": {"language": "zh", "proxy": ""},
        "model": {"provider": "codex", "custom_provider": "codex", "quick": False},
        "provider": {
            "codex": {"api": "openai", "endpoint": "responses", "url": "https://relay.example/v1", "model": "gpt-6.1-sol", "key_env": "SAYHAND_OLD_WORK_KEY", "effort": "low", "think": "low", "max_output_tokens": 8192, "key_header": "", "websocket": False, "live": "transcribe" if always else "", "transcribe": "deepseek"},
            "deepseek": {"url": "https://api.deepseek.com", "key_env": "OLD_DEEPSEEK_KEY"},
        },
        "transcribe": {
            "deepseek": {"model": "asr", "url": "https://api.deepseek.com", "key_env": "OLD_CLOUD_SPEECH_KEY"},
            "openai": {"model": "SenseVoiceSmall", "url": "http://127.0.0.1:18000/v1", "key_env": "OLD_LOCAL_SPEECH_KEY", "streaming_model": ""},
        },
        "hotkeys": {"talk": "f8"}, "audio": {"microphone": "Synthetic microphone"},
        "session": {"ask_first": True, "go_on_s": 3.0},
        "budget": {"daily_usd": 1.0},
    }


class MappingTests(unittest.TestCase):
    def test_codex_responses_sol_low_and_cloud_native_asr_are_preserved(self):
        target, warnings = migration.migrate(legacy())
        self.assertEqual(target["model"]["provider"], "custom")
        work = target["service"][target["provider"]["custom"]["service"]]
        self.assertEqual((work["format"], work["model"], work["effort"]), ("responses", "gpt-6.1-sol", "low"))
        self.assertEqual(work["key_env"], "SAYHAND_OLD_WORK_KEY")
        self.assertEqual(target["provider"]["custom"]["think"], "low")
        self.assertEqual(target["provider"]["custom"]["small_height"], 600)
        self.assertEqual(target["provider"]["custom"]["keep_tokens"], 32_000)
        self.assertEqual(target["hear"], {"by": "deepseek", "always": True})
        self.assertEqual(target["transcribe"]["deepseek"]["key_env"], "OLD_CLOUD_SPEECH_KEY")
        self.assertEqual(target["transcribe"]["deepseek"]["model"], "asr")
        self.assertEqual(target["transcribe"]["deepseek"]["streaming_model"], "")
        backups = [s for s in target["service"].values() if s.get("backup")]
        self.assertEqual(len(backups), 1)
        self.assertEqual((backups[0]["speech_model"], backups[0]["key_env"]), ("SenseVoiceSmall", "OLD_LOCAL_SPEECH_KEY"))
        self.assertNotIn("custom", target["transcribe"])
        self.assertIn("local_backup_preserved_inactive", warnings)
        text = migration.render(target)
        self.assertEqual(tomllib.loads(text)["model"]["provider"], "custom")
        self.assertNotIn("websocket", text)
        self.assertNotIn("custom_provider", text)

    def test_key_mode_stays_key_mode(self):
        target, _ = migration.migrate(legacy(False))
        self.assertEqual(target["hear"], {"by": "deepseek", "always": False})

    def test_only_matching_old_speed_presets_are_converted_and_manual_resolution_wins(self):
        for legacy_values, expected in [((True, True, 4000), "fast"), ((False, False, 0), "normal"), ((True, False, 3000), None)]:
            source = legacy()
            knobs = dict(zip(("ahead", "twice", "plain_after_ms"), legacy_values))
            source["provider"]["deepseek"].update(knobs)
            source["provider"]["codex"].update(twice=False, small_height=720, keep_tokens=13_000)
            target, _ = migration.migrate(source)
            ds = target["provider"]["deepseek"]
            self.assertEqual(ds.get("speed"), expected)
            for name, value in knobs.items():
                self.assertEqual(ds.get(name), None if expected else value)
            work = target["provider"]["custom"]
            self.assertEqual((work["small_height"], work["keep_tokens"]), (720, 13_000))
            self.assertNotIn("twice", work)
            self.assertEqual(work["speed"], "normal")

    def test_misclassified_deepseek_slot_is_repaired_without_changing_key_reference(self):
        source = legacy()
        source["provider"].pop("deepseek")
        source["provider"]["codex"]["transcribe"] = "openai"
        source["transcribe"] = {"openai": {"url": "https://api.deepseek.com/v1/tools/asr", "model": "asr", "key_env": "SAYHAND_OLD_SPEECH_KEY"}}
        target, _ = migration.migrate(source)
        self.assertEqual(target["hear"]["by"], "deepseek")
        self.assertEqual(target["transcribe"]["deepseek"]["url"], "https://api.deepseek.com")
        self.assertEqual(target["transcribe"]["deepseek"]["key_env"], "SAYHAND_OLD_SPEECH_KEY")

    def test_cloud_reference_is_preferred_over_selected_local_backup(self):
        source = legacy()
        source["provider"]["codex"]["transcribe"] = "openai"
        target, warnings = migration.migrate(source)
        self.assertEqual(target["hear"]["by"], "deepseek")
        self.assertIn("deepseek_cloud_reference_preferred", warnings)

    def test_local_only_source_does_not_start_a_local_backup(self):
        source = legacy()
        source["provider"].pop("deepseek")
        source["provider"]["codex"]["transcribe"] = "openai"
        source["transcribe"].pop("deepseek")
        target, warnings = migration.migrate(source)
        self.assertEqual(target["hear"], {"by": "none", "always": False})
        self.assertIn("no_cloud_speech_selected", warnings)
        self.assertTrue(next(s for s in target["service"].values() if "speech_model" in s)["backup"])

    def test_independent_live_and_inactive_local_backup_are_preserved(self):
        source = legacy()
        source["provider"]["codex"]["live"] = "gpt-live-1.2"
        source["live"] = {"model": "gpt-live-1.2", "url": "https://voice.example/v1", "key_env": "OLD_LIVE_KEY", "watch": False}
        target, _ = migration.migrate(source)
        self.assertEqual(target["hear"], {"by": "openai", "always": True})
        self.assertEqual(target["live"]["key_env"], "OLD_LIVE_KEY")
        self.assertTrue(all(s.get("backup") for s in target["service"].values() if "speech_model" in s))

    def test_empty_source_uses_defaults_and_renders_empty_tables_safely(self):
        target, _ = migration.migrate({})
        text = migration.render(target)
        self.assertEqual(tomllib.loads(text)["model"]["provider"], "openai")
        self.assertEqual(target["hear"]["always"], False)

    def test_work_protocol_aliases_are_explicit_and_ids_are_sanitized(self):
        for old, expected in (("chat_completions", "chat"), ("messages", "messages"), ("generate_content", "generate_content")):
            source = legacy()
            source["provider"]["codex"]["endpoint"] = old
            source["provider"]["another-profile"] = {"api": "openai", "url": "https://other.example/v1", "model": "other", "key_env": "OTHER_WORK_KEY"}
            target, _ = migration.migrate(source)
            self.assertEqual(target["service"]["codex"]["format"], expected)
            self.assertIn("another_profile", target["service"])
            self.assertNotIn("another-profile", migration.field_names(target))

    def test_shared_cross_origin_credential_reference_is_not_silently_rebound(self):
        source = legacy()
        source["transcribe"]["openai"]["key_env"] = "SAYHAND_OLD_WORK_KEY"
        with self.assertRaisesRegex(migration.MigrationError, "shared_key_reference_across_origins"):
            migration.migrate(source)

    def test_inline_credentials_are_rejected_even_in_ignored_sections(self):
        bad = [
            {"api_key": "opaque-value"}, {"ignored": {"password": "opaque-value"}},
            {"ignored": {"Authorization": "opaque-value"}}, {"key_env": "sk-private-value"},
            {"comment": "Bearer opaque-value"}, {"ignored": "sk-private-value"},
            {"ignored": {"my_api_key": "opaque-value"}}, {"ignored": {"auth_token": "opaque-value"}},
        ]
        for extra in bad:
            with self.subTest(extra=list(extra)):
                source = legacy()
                source.update(extra)
                with self.assertRaises(migration.MigrationError):
                    migration.migrate(source)

    def test_credential_bearing_or_ambiguous_addresses_are_rejected(self):
        for url in ("https://name:password@example.com/v1", "https://name@example.com/v1", "https://example.com/v1?api_key=opaque", "https://example.com/v1?%61pi_key=opaque", "https://example.com/v1?region=cn", "https://example.com/#token", "http://remote.example/v1", "https://example.com/%0asecret"):
            with self.subTest(kind=url.split(":", 1)[0]):
                source = legacy()
                source["provider"]["codex"]["url"] = url
                with self.assertRaises(migration.MigrationError):
                    migration.migrate(source)

    def test_no_environment_values_or_other_files_are_read_by_mapping(self):
        with mock.patch("os.getenv", side_effect=AssertionError("environment must not be read")), mock.patch("builtins.open", side_effect=AssertionError("mapping must not open files")):
            target, _ = migration.migrate(legacy())
        self.assertEqual(target["service"]["codex"]["key_env"], "SAYHAND_OLD_WORK_KEY")


class CliTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix="sayhand-migration-synthetic-")
        self.addCleanup(self.directory.cleanup)
        self.folder = Path(self.directory.name)
        self.source = self.folder / "old.toml"
        # render is a generic TOML writer; it performs no file access.
        self.source.write_text(migration.render(legacy()), encoding="utf-8")

    def run_cli(self, arguments):
        out, error = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(error):
            code = migration.main(arguments)
        return code, out.getvalue(), error.getvalue()

    def test_default_preview_prints_only_safe_field_names_and_writes_nothing(self):
        before = self.source.read_bytes()
        code, out, error = self.run_cli([str(self.source)])
        self.assertEqual((code, error), (0, ""))
        report = json.loads(out)
        self.assertFalse(report["created"])
        self.assertIn("service.<id>.key_env", report["fields"])
        for value in ("relay.example", "gpt-6.1-sol", "SAYHAND_OLD_WORK_KEY", "Synthetic microphone", str(self.source)):
            self.assertNotIn(value, out)
        self.assertEqual(list(self.folder.iterdir()), [self.source])
        self.assertEqual(self.source.read_bytes(), before)

    def test_output_is_exclusive_and_the_original_is_unchanged(self):
        before = self.source.read_bytes()
        output = self.folder / "settings.toml"
        code, out, error = self.run_cli([str(self.source), "--output", str(output)])
        self.assertEqual((code, error), (0, ""))
        self.assertTrue(json.loads(out)["created"])
        result = output.read_bytes()
        self.assertEqual(tomllib.loads(result.decode())["hear"]["by"], "deepseek")
        code, out, error = self.run_cli([str(self.source), "--output", str(output)])
        self.assertEqual((code, out), (2, ""))
        self.assertEqual(json.loads(error)["error"], "output_already_exists")
        self.assertEqual((output.read_bytes(), self.source.read_bytes()), (result, before))

    def test_invalid_config_and_arguments_never_echo_input_or_secrets(self):
        marker = "opaque-private-value"
        self.source.write_text('api_key = "' + marker + '"\n', encoding="utf-8")
        code, out, error = self.run_cli([str(self.source)])
        self.assertEqual((code, out), (2, ""))
        self.assertNotIn(marker, error)
        code, out, error = self.run_cli([str(self.source), "--api-key", marker])
        self.assertEqual((code, out), (2, ""))
        self.assertNotIn(marker, error)
        self.assertEqual(json.loads(error)["error"], "invalid_arguments")

    def test_a_secret_in_a_comment_is_not_imported_or_echoed(self):
        self.source.write_text('# sk-private-comment\n[model]\nprovider="openai"\n', encoding="utf-8")
        output = self.folder / "settings.toml"
        code, out, error = self.run_cli([str(self.source), "--output", str(output)])
        self.assertEqual((code, out), (2, ""))
        self.assertNotIn("private-comment", error)
        self.assertFalse(output.exists())
        self.source.write_text('# api_key = "opaque-private-value"\n[model]\nprovider="openai"\n', encoding="utf-8")
        code, out, error = self.run_cli([str(self.source)])
        self.assertEqual((code, out), (2, ""))
        self.assertNotIn("opaque-private-value", error)

    def test_non_toml_sources_and_missing_output_parents_are_refused(self):
        other = self.folder / ".env"
        other.write_text("not read", encoding="utf-8")
        code, out, error = self.run_cli([str(other)])
        self.assertEqual(json.loads(error)["error"], "source_must_be_a_regular_toml_file")
        code, out, error = self.run_cli([str(self.source), "--output", str(self.folder / "missing" / "settings.toml")])
        self.assertEqual((code, out), (2, ""))
        self.assertEqual(json.loads(error)["error"], "output_parent_missing")

    def test_real_cli_process_uses_only_the_synthetic_source_and_safe_report(self):
        completed = subprocess.run([sys.executable, "-B", str(Path(__file__).with_name("migrate.py")), str(self.source)], capture_output=True, text=True, check=False)
        self.assertEqual((completed.returncode, completed.stderr), (0, ""))
        self.assertFalse(json.loads(completed.stdout)["created"])
        self.assertNotIn("relay.example", completed.stdout)
        self.assertEqual(list(self.folder.iterdir()), [self.source])


if __name__ == "__main__":
    unittest.main()
