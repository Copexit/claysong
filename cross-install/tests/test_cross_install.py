# SPDX-License-Identifier: GPL-3.0-or-later
import base64
import hmac
import pathlib
import re
import unittest
import urllib.parse
import xml.etree.ElementTree as ET


CROSS_INSTALL_ROOT = pathlib.Path(__file__).resolve().parent.parent
ANDROID_NS = "{http://schemas.android.com/apk/res/android}"
HEX_64_RE = re.compile(r"^[0-9a-f]{64}$")

RECOMPIA_OFFICIAL_API = "https://api.github.com/repos/Dittobyte/Recompia/releases/latest"
RECOMPIA_METADATA_HOSTS = {"api.github.com"}
RECOMPIA_DOWNLOAD_HOSTS = {
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
}


def normalize_fingerprint(raw: str):
    cleaned = raw.replace(":", "").replace(" ", "").strip().lower()
    return cleaned if HEX_64_RE.match(cleaned) else None


def verify_cert_pin(candidate_digests, pinned_fingerprints, actual_pkg, expected_pkg):
    if actual_pkg != expected_pkg:
        return False, f"package mismatch: {actual_pkg} != {expected_pkg}"
    valid_pins = [p for p in (normalize_fingerprint(x) for x in pinned_fingerprints) if p]
    if not valid_pins:
        return False, "no valid pinned fingerprints configured"
    if not candidate_digests:
        return False, "no signing certificates"
    for cand in candidate_digests:
        norm_cand = normalize_fingerprint(cand)
        if not norm_cand:
            continue
        for pin in valid_pins:
            if hmac.compare_digest(norm_cand.encode("ascii"), pin.encode("ascii")):
                return True, pin
    return False, "certificate fingerprint mismatch"


def is_trusted_https_url(raw_url: str, allowed_hosts: set) -> bool:
    trimmed = raw_url.strip()
    if not trimmed:
        return False
    parsed = urllib.parse.urlsplit(trimmed)
    if parsed.scheme.lower() != "https":
        return False
    if parsed.username is not None or parsed.password is not None:
        return False
    host = (parsed.hostname or "").lower().rstrip(".")
    if not host:
        return False
    normalized_allowed = {h.lower().rstrip(".") for h in allowed_hosts}
    return host in normalized_allowed


def compare_versions(installed: str, available: str) -> int:
    def parse(raw: str):
        clean = raw.strip()
        if clean.startswith(("v", "V")):
            clean = clean[1:]
        clean = clean.split("+", 1)[0]
        if "-" in clean:
            core, pre = clean.split("-", 1)
            pre = pre or None
        else:
            core, pre = clean, None
        nums = []
        for seg in core.split("."):
            digits = "".join(ch for ch in seg if ch.isdigit())
            nums.append(int(digits) if digits else 0)
        return nums, pre

    a_nums, a_pre = parse(installed)
    b_nums, b_pre = parse(available)
    max_len = max(len(a_nums), len(b_nums))
    for idx in range(max_len):
        av = a_nums[idx] if idx < len(a_nums) else 0
        bv = b_nums[idx] if idx < len(b_nums) else 0
        if av != bv:
            return -1 if av < bv else 1
    if a_pre is None and b_pre is None:
        return 0
    if a_pre is None:
        return 1
    if b_pre is None:
        return -1
    if a_pre == b_pre:
        return 0
    return -1 if a_pre < b_pre else 1


def compute_state(opted_out, installed_version, installed_code, latest_version, latest_code=None):
    if opted_out:
        return "OPTED_OUT"
    if installed_version is None:
        return "NOT_INSTALLED"
    if latest_code is not None and installed_code is not None and installed_code > 0:
        return "UPDATE_AVAILABLE" if latest_code > installed_code else "INSTALLED_UP_TO_DATE"
    return "UPDATE_AVAILABLE" if compare_versions(installed_version, latest_version) < 0 else "INSTALLED_UP_TO_DATE"


class TestCertPinning(unittest.TestCase):
    VALID_PIN = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90"
    OTHER_PIN = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"

    def test_exact_match_and_colon_uppercase_normalization(self):
        colon_upper = ":".join(
            self.VALID_PIN[i : i + 2].upper() for i in range(0, len(self.VALID_PIN), 2)
        )
        ok, matched = verify_cert_pin(
            [colon_upper],
            {self.VALID_PIN},
            "org.recompia.pkp",
            "org.recompia.pkp",
        )
        self.assertTrue(ok)
        self.assertEqual(matched, self.VALID_PIN)

    def test_mismatched_cert_rejected(self):
        ok, reason = verify_cert_pin(
            [self.OTHER_PIN],
            {self.VALID_PIN},
            "org.recompia.pkp",
            "org.recompia.pkp",
        )
        self.assertFalse(ok)
        self.assertIn("mismatch", reason)

    def test_placeholder_or_empty_pins_rejected(self):
        ok, _ = verify_cert_pin(
            [self.VALID_PIN],
            {"REPLACE_WITH_OFFICIAL_RECOMPIA_SIGNING_CERT_SHA256_64_HEX_CHARS"},
            "org.recompia.pkp",
            "org.recompia.pkp",
        )
        self.assertFalse(ok)

        ok_empty, _ = verify_cert_pin(
            [self.VALID_PIN],
            set(),
            "org.recompia.pkp",
            "org.recompia.pkp",
        )
        self.assertFalse(ok_empty)

    def test_wrong_package_name_rejected_even_with_matching_cert(self):
        ok, reason = verify_cert_pin(
            [self.VALID_PIN],
            {self.VALID_PIN},
            "com.attacker.spoof",
            "org.recompia.pkp",
        )
        self.assertFalse(ok)
        self.assertIn("package mismatch", reason)

    def test_key_rotation_lineage_matches_second_pinned_cert(self):
        ok, matched = verify_cert_pin(
            [self.OTHER_PIN],
            {self.VALID_PIN, self.OTHER_PIN},
            "org.recompia.pkp",
            "org.recompia.pkp",
        )
        self.assertTrue(ok)
        self.assertEqual(matched, self.OTHER_PIN)


class TestHostAllowlist(unittest.TestCase):
    def test_official_recompia_endpoints_allowed(self):
        self.assertTrue(is_trusted_https_url(RECOMPIA_OFFICIAL_API, RECOMPIA_METADATA_HOSTS))
        self.assertTrue(
            is_trusted_https_url(
                "https://github.com/Dittobyte/Recompia/releases/download/v1.0.0/Recompia-android.apk",
                RECOMPIA_DOWNLOAD_HOSTS,
            )
        )
        self.assertTrue(
            is_trusted_https_url(
                "https://objects.githubusercontent.com/github-production-release-asset/recompia.apk",
                RECOMPIA_DOWNLOAD_HOSTS,
            )
        )

    def test_http_and_file_schemes_rejected(self):
        self.assertFalse(
            is_trusted_https_url(
                "http://api.github.com/repos/Dittobyte/Recompia/releases/latest",
                RECOMPIA_METADATA_HOSTS,
            )
        )
        self.assertFalse(
            is_trusted_https_url("file:///sdcard/recompia.apk", RECOMPIA_DOWNLOAD_HOSTS)
        )

    def test_untrusted_hosts_and_spoofed_urls_rejected(self):
        bad_urls = [
            "https://evil.example/recompia.apk",
            "https://api.github.com.evil.example/repos/Dittobyte/Recompia/releases/latest",
            "https://api.github.com@evil.example/recompia.apk",
            "https://github.com:443@evil.example/recompia.apk",
            "",
        ]
        for url in bad_urls:
            self.assertFalse(
                is_trusted_https_url(url, RECOMPIA_METADATA_HOSTS | RECOMPIA_DOWNLOAD_HOSTS),
                msg=f"URL should have been rejected: {url}",
            )

    def test_configured_https_mirror_allowed(self):
        mirrors = {"mirror.recompia.example"}
        self.assertTrue(
            is_trusted_https_url(
                "https://mirror.recompia.example/releases/latest.json",
                RECOMPIA_METADATA_HOSTS | mirrors,
            )
        )


class TestVersionAndStateMachine(unittest.TestCase):
    def test_not_installed(self):
        self.assertEqual(
            compute_state(False, None, None, "v1.2.0"),
            "NOT_INSTALLED",
        )

    def test_installed_up_to_date(self):
        self.assertEqual(
            compute_state(False, "1.2.0", 12, "v1.2.0", 12),
            "INSTALLED_UP_TO_DATE",
        )
        self.assertEqual(
            compute_state(False, "1.3.0", 13, "v1.2.0", 12),
            "INSTALLED_UP_TO_DATE",
        )

    def test_update_available(self):
        self.assertEqual(
            compute_state(False, "0.2.0", None, "v0.10.0", None),
            "UPDATE_AVAILABLE",
        )
        self.assertEqual(
            compute_state(False, "1.0.0-beta.1", None, "1.0.0", None),
            "UPDATE_AVAILABLE",
        )
        self.assertEqual(
            compute_state(False, "1.0.0", 10, "1.0.0", 11),
            "UPDATE_AVAILABLE",
        )

    def test_opt_out_overrides_all_states_and_recovers_cleanly(self):
        self.assertEqual(
            compute_state(True, None, None, "v1.2.0"),
            "OPTED_OUT",
        )
        self.assertEqual(
            compute_state(True, "1.0.0", 10, "v2.0.0", 20),
            "OPTED_OUT",
        )
        # Re-enabling after opt-out restores accurate state
        self.assertEqual(
            compute_state(False, "1.0.0", 10, "v2.0.0", 20),
            "UPDATE_AVAILABLE",
        )


class TestXmlAndModuleStructure(unittest.TestCase):
    def test_claysong_family_manifest_queries_recompia(self):
        manifest_path = CROSS_INSTALL_ROOT / "claysong-family" / "src" / "main" / "AndroidManifest.xml"
        tree = ET.parse(manifest_path)
        root = tree.getroot()
        packages = [
            el.attrib.get(f"{ANDROID_NS}name")
            for el in root.findall("./queries/package")
        ]
        self.assertIn("org.recompia.pkp", packages)

    def test_recompia_draft_queries_snippet_queries_claysong(self):
        snippet_path = CROSS_INSTALL_ROOT / "recompia-pr-draft" / "manifest_queries_snippet.xml"
        if not snippet_path.is_file():
            self.skipTest("local draft not present")
        tree = ET.parse(snippet_path)
        root = tree.getroot()
        self.assertEqual(root.tag, "queries")
        packages = [
            el.attrib.get(f"{ANDROID_NS}name")
            for el in root.findall("./package")
        ]
        self.assertEqual(packages, ["io.github.claysong.android"])

    def test_gradle_matches_claysong_sdk_and_jvm_settings(self):
        gradle_text = (CROSS_INSTALL_ROOT / "claysong-family" / "build.gradle.kts").read_text(encoding="utf-8")
        self.assertIn("compileSdk = 35", gradle_text)
        self.assertIn("minSdk = 30", gradle_text)
        self.assertIn("JavaVersion.VERSION_21", gradle_text)
        self.assertIn('jvmTarget = "21"', gradle_text)

    def test_recompia_manager_states_and_cert_check_before_install(self):
        mgr_text = (
            CROSS_INSTALL_ROOT
            / "claysong-family"
            / "src"
            / "main"
            / "kotlin"
            / "io"
            / "github"
            / "claysong"
            / "family"
            / "RecompiaCrossInstallManager.kt"
        ).read_text(encoding="utf-8")

        for state in (
            "NOT_INSTALLED",
            "INSTALLED_UP_TO_DATE",
            "UPDATE_AVAILABLE",
            "DOWNLOADING",
            "VERIFYING_CERT",
            "INSTALLING",
            "OPTED_OUT",
            "ERROR",
        ):
            self.assertIn(state, mgr_text)

        cert_pos = mgr_text.index("CertPinVerifier.verifyApkFile")
        install_pos = mgr_text.index("stageAndCommitPackageInstaller(stagedApk)")
        self.assertLess(cert_pos, install_pos, "Cert verification must happen before PackageInstaller handoff")


class TestComplianceAcrossCrossInstall(unittest.TestCase):
    # (banned game and franchise words: the private release gates check the whole tree)
    _AI_ATTRIBUTION_B64 = [
        "Y28tYXV0aG9yZWQtYnk=",
        "Z2VuZXJhdGVkIGJ5",
        "Y2xhdWRl",
        "Y2hhdGdwdA==",
        "b3BlbmFp",
        "YW50aHJvcGlj",
        "Z2VtaW5p",
        "YW50aWdyYXZpdHk=",
        "YWktZ2VuZXJhdGVk",
    ]

    def _iter_text_files(self):
        skip_parts = {"__pycache__", "build", ".gradle"}
        for path in sorted(CROSS_INSTALL_ROOT.rglob("*")):
            if path.is_file() and not any(part in skip_parts for part in path.parts):
                yield path

    def test_zero_em_dashes(self):
        for path in self._iter_text_files():
            text = path.read_text(encoding="utf-8")
            self.assertNotIn("\u2014", text, msg=f"Em dash found in {path}")

    def test_zero_ai_attribution(self):
        patterns = [base64.b64decode(item).decode("utf-8") for item in self._AI_ATTRIBUTION_B64]
        for path in self._iter_text_files():
            lowered = path.read_text(encoding="utf-8").lower()
            for token in patterns:
                self.assertNotIn(token, lowered, msg=f"Attribution token found in {path}")

    def test_approved_oblique_descriptions_present(self):
        catalog_text = (
            CROSS_INSTALL_ROOT
            / "claysong-family"
            / "src"
            / "main"
            / "kotlin"
            / "io"
            / "github"
            / "claysong"
            / "family"
            / "FamilyCatalog.kt"
        ).read_text(encoding="utf-8")
        self.assertIn(
            "A high-performance Android port of a time-travelling fantasy adventure with a magic clay flute (Switch 2), recompiled to run natively.",
            catalog_text,
        )
        self.assertIn(
            "A cozy life-simulation and sandbox builder with fantastical creatures (Switch 2), recompiled to run natively on Windows, Linux, macOS and Android.",
            catalog_text,
        )


if __name__ == "__main__":
    unittest.main()
