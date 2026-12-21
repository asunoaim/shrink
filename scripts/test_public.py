import unittest

from check_public import check, notes


class PublicationTests(unittest.TestCase):
    def test_build_paths(self):
        prefix = b"/".join([b"C:", b"Users", b""])
        for encoding in ("ascii", "utf-16le"):
            with self.assertRaises(SystemExit):
                check((prefix + b"example/.cargo").decode().encode(encoding), "payload", True)
        check(prefix + b"runneradmin/.cargo", "payload", True)

    def test_private_text(self):
        for value in (b"example@" + b"example.invalid", b"ghp_" + b"x" * 36):
            with self.assertRaises(SystemExit):
                check(value, "message")

    def test_incomplete_notes(self):
        with self.assertRaises(SystemExit):
            notes("1.0.0", "## shrink 1.0.0: forgot the changes")
