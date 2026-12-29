"""No microphone, real service or installed profile is used."""
from pathlib import Path
import tempfile
import unittest

import local_speech


class LocalSpeechTests(unittest.TestCase):
    def test_model_markup_is_removed_without_guessing_an_application_or_intent(self):
        for text in ["打开扣扣", "先不要打开抠抠", "关闭腾讯 QQ", "打开 q q", "不要打开任何软件",
                     "在文档里写打开这个词", "Open Astro Note, then do nothing.", "查看日历",
                     *(f"请切换到 Workbench {n}" for n in range(128))]:
            raw = f"<|zh|><|NEUTRAL|><|Speech|><|withitn|>  {text}  "
            self.assertEqual(local_speech.normalize(raw), text)

    def test_old_hook_is_entirely_replaced_without_running_the_server_or_overwriting_files(self):
        source = ("import re, unicodedata\n\ndef normalize(text):\n    return 'fixed app'\n\n"
                  "raise AssertionError('server must not execute')\n")
        with tempfile.TemporaryDirectory() as d:
            old, new = Path(d) / "old.py", Path(d) / "server.py"
            old.write_text(source, encoding="utf-8")
            local_speech.prepare(old, new)
            self.assertEqual(old.read_text(encoding="utf-8"), source)
            current = new.read_text(encoding="utf-8")
            self.assertNotIn("fixed app", current)
            self.assertIn("server must not execute", current)
            self.assertEqual(local_speech.render_server(current), current)
            with self.assertRaises(FileExistsError):
                local_speech.prepare(old, new)

    def test_ambiguous_or_unrecognised_source_is_rejected(self):
        for code in ["", "def normalize(text): pass", "def normalize(text, mode): pass",
                     "def normalize(text): pass\ndef normalize(text): pass"]:
            with self.assertRaises(ValueError):
                local_speech.render_server("import re, unicodedata\n" + code if code != "def normalize(text): pass" else code)
