"""Certificate output from the same preview APK on Android Build Tools 35 and 37."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "preview"))
try:
    from verify_packages import ANDROID_CERT_SHA256, check_android_signer
finally:
    sys.path.pop(0)


class PreviewSigner(unittest.TestCase):
    COUNT = "Number of signers: 1\n"
    CERT = f"certificate SHA-256 digest: {ANDROID_CERT_SHA256}"

    def test_same_certificate_on_both_tool_versions(self):
        for prefix in ("Signer #1", "V3.0 Signer:"):
            with self.subTest(prefix=prefix):
                check_android_signer(f"Verifies\n{self.COUNT}{prefix} {self.CERT}\r\n")

    def test_rejects_missing_or_wrong_certificate_and_non_signer_digests(self):
        for line in ("", "V3.0 Signer: certificate SHA-256 digest: " + "0" * 64,
                     "Signer #1 " + self.CERT[:-1], "Source Stamp Signer: " + self.CERT,
                     "Signer #1 " + self.CERT.replace("certificate", "public key")):
            with self.subTest(line=line), self.assertRaises(ValueError):
                check_android_signer(self.COUNT + line)

    def test_rejects_extra_signers_even_if_one_digest_matches(self):
        valid = f"V3.0 Signer: {self.CERT}"
        for output in (valid, "Number of signers: 2\n" + valid,
                       self.COUNT + valid + "\nSigner #2 " + self.CERT,
                       self.COUNT + valid + "\nUnknown signer: " + self.CERT):
            with self.subTest(output=output), self.assertRaises(ValueError):
                check_android_signer(output)
