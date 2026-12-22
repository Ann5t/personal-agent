"""Release checks for native payloads and output from Android Build Tools 35 and 37."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "preview"))
try:
    from package import check_build_paths
    from verify_packages import ANDROID_CERT_SHA256, check_android_signer, check_glibc
finally:
    sys.path.pop(0)


class PreviewPaths(unittest.TestCase):
    def test_native_payloads_must_not_name_the_build_user(self):
        for path in (r"C:\Users\Alice\.cargo\registry", "D:/Users/Alice/src/main.rs",
                     "/home/alice/.cargo/registry/src", "/mnt/c/Users/Alice/src"):
            for encoding in ("utf8", "utf-16le"):
                with self.subTest(path=path, encoding=encoding), self.assertRaises(ValueError):
                    check_build_paths(b"\x00" + path.encode(encoding), "test.so")
        check_build_paths(b"/builder/.cargo/registry/src", "test.so")


class PreviewLinux(unittest.TestCase):
    def test_release_host_must_not_raise_minimum_glibc(self):
        versions = "Name: GLIBC_2.9  Flags: none\nName: GLIBC_2.34  Flags: none"
        check_glibc(versions, 34)
        desktop = versions + "\nName: GLIBC_2.35  Flags: none"
        check_glibc(desktop, 35)
        with self.assertRaises(ValueError):
            check_glibc(desktop, 34)
        for bad in ("", "Name: GLIBC_2.43", "Name: GLIBC_2.35.1", "Name: GLIBC_ABI_DT_RELR"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                check_glibc(bad, 35)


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
