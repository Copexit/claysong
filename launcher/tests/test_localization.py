#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""
Localization parity and compliance unit tests for Claysong Android string tables.
Validates English (values/strings.xml) against all 6 translated locales:
Spanish (es), French (fr), German (de), Portuguese (pt), Italian (it), and Japanese (ja).
"""

import re
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

LAUNCHER_ROOT = Path(__file__).resolve().parent.parent
APP_RES = LAUNCHER_ROOT / "claysong-android" / "src" / "main" / "res"
TRANSLATED_LOCALES = ("es", "fr", "de", "pt", "it", "ja")
NEW_SPDX_LOCALES = ("fr", "de", "pt", "it", "ja")

# Matches Android/Java format specifiers such as %1$s, %2$d, %s, %d, %.1f; a literal %% is consumed first
# (otherwise "%1$d%% faster" also yields a phantom "% f" spec)
FORMAT_SPEC_RE = re.compile(r"%%|%(?:\d+\$)?[-#+ 0,(]*(?:\d+)?(?:\.\d+)?[bBhHsScCdoxXeEfgGaAtT]")
# Matches unescaped apostrophes in Android string text (excluding \')
UNESCAPED_APOSTROPHE_RE = re.compile(r"(?<!\\)'")


def load_strings(xml_path: Path) -> dict[str, str]:
    tree = ET.parse(xml_path)
    root = tree.getroot()
    if root.tag != "resources":
        raise AssertionError(f"Expected <resources> root in {xml_path}, got <{root.tag}>")
    entries: dict[str, str] = {}
    for el in root.findall("string"):
        key = el.attrib.get("name")
        if not key:
            raise AssertionError(f"Found <string> without name attribute in {xml_path}")
        if key in entries:
            raise AssertionError(f"Duplicate string key '{key}' in {xml_path}")
        if el.attrib.get("translatable") == "false":   # names (Bitcoin, Lightning, ...): only in the base file
            continue
        entries[key] = "".join(el.itertext())
    return entries


class TestAndroidLocalizationParity(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.en_path = APP_RES / "values" / "strings.xml"
        cls.en_strings = load_strings(cls.en_path)

    def test_all_locale_files_exist_and_are_valid_xml(self):
        self.assertTrue(self.en_path.exists(), f"Missing source file {self.en_path}")
        self.assertGreater(len(self.en_strings), 0, "English strings.xml must not be empty")
        for locale in TRANSLATED_LOCALES:
            path = APP_RES / f"values-{locale}" / "strings.xml"
            self.assertTrue(path.exists(), f"Missing locale file: {path}")
            parsed = load_strings(path)
            self.assertGreater(len(parsed), 0, f"Locale {locale} strings.xml is empty")

    def test_exact_key_parity_across_all_locales(self):
        en_keys = set(self.en_strings.keys())
        for locale in TRANSLATED_LOCALES:
            path = APP_RES / f"values-{locale}" / "strings.xml"
            loc_strings = load_strings(path)
            loc_keys = set(loc_strings.keys())
            missing = sorted(en_keys - loc_keys)
            extra = sorted(loc_keys - en_keys)
            self.assertEqual(
                missing,
                [],
                f"Locale '{locale}' is missing keys: {missing}",
            )
            self.assertEqual(
                extra,
                [],
                f"Locale '{locale}' has extra stray keys: {extra}",
            )

    def test_no_empty_string_values(self):
        for key, value in self.en_strings.items():
            self.assertTrue(value.strip(), f"English key '{key}' has empty value")
        for locale in TRANSLATED_LOCALES:
            path = APP_RES / f"values-{locale}" / "strings.xml"
            loc_strings = load_strings(path)
            for key, value in loc_strings.items():
                self.assertTrue(
                    value.strip(),
                    f"Locale '{locale}' key '{key}' has empty value",
                )

    def test_format_specifiers_match_english_key_for_key(self):
        for locale in TRANSLATED_LOCALES:
            path = APP_RES / f"values-{locale}" / "strings.xml"
            loc_strings = load_strings(path)
            for key, en_val in self.en_strings.items():
                en_specs = sorted(FORMAT_SPEC_RE.findall(en_val))
                loc_specs = sorted(FORMAT_SPEC_RE.findall(loc_strings[key]))
                self.assertEqual(
                    loc_specs,
                    en_specs,
                    f"Format specifier mismatch for locale '{locale}' key '{key}': "
                    f"expected {en_specs}, got {loc_specs}",
                )

    def test_android_xml_escaping_and_compliance_headers(self):
        for locale in TRANSLATED_LOCALES:
            path = APP_RES / f"values-{locale}" / "strings.xml"
            raw = path.read_text(encoding="utf-8")
            self.assertNotIn("\u2014", raw, f"Em dash found in {path}")
            if locale in NEW_SPDX_LOCALES:
                self.assertIn(
                    "SPDX-License-Identifier: GPL-3.0-or-later",
                    raw,
                    f"Missing SPDX license header in {path}",
                )
            loc_strings = load_strings(path)
            for key, value in loc_strings.items():
                self.assertIsNone(
                    UNESCAPED_APOSTROPHE_RE.search(value),
                    f"Unescaped apostrophe in locale '{locale}' key '{key}': {value!r}",
                )


if __name__ == "__main__":
    unittest.main(verbosity=2)
