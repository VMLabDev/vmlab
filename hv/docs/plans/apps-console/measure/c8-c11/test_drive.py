import subprocess
import unittest
from unittest.mock import patch

import drive


class RegionTests(unittest.TestCase):
    def test_preserves_leading_raster_whitespace(self):
        headers = (
            b"P6\n2 1\n255\n",
            b"P6\n# dimensions\r\n2 # width\n1\t# maxval\n255 ",
        )
        for header in headers:
            for first_byte in (0x20, 0x0a):
                with self.subTest(header=header, first_byte=first_byte):
                    ppm = header + bytes((first_byte, 35, 10, 40, 50, 60))
                    result = subprocess.CompletedProcess(["grim"], 0, stdout=ppm)
                    with patch.object(drive, "wl_env", return_value={}), patch.object(
                        drive.subprocess, "run", return_value=result
                    ):
                        self.assertEqual(
                            drive.region(0, 0, 2, 1),
                            [[(first_byte, 35, 10), (40, 50, 60)]],
                        )
