"""Run on the build host with python3 scripts/test_docs_deploy.py."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class DeployTest(unittest.TestCase):
    def test_deploy(self):
        with tempfile.TemporaryDirectory() as tmp:
            leftover = Path('docs/_site/removed-page.html')
            leftover.parent.mkdir(exist_ok=True)
            leftover.touch()
            upload = Path(tmp, 'npx')
            upload.write_text("""#!/bin/sh
set -eu
test "$*" = "--yes wrangler@4.177.0 pages deploy docs/_site --project-name vmlab --branch main --commit-hash $(git rev-parse HEAD)"
test "$CLOUDFLARE_API_TOKEN" = fixture-token
test "$CLOUDFLARE_ACCOUNT_ID" = fixture-account
test ! -e docs/_site/removed-page.html
test -s docs/_site/index.html
test -s docs/_site/manual/index.html
cmp install.sh docs/_site/install.sh
cmp install.ps1 docs/_site/install.ps1
test -s docs/_site/manual/gs_install_windows.html
touch "$0.called"
""")
            upload.chmod(0o755)
            env = dict(os.environ, PATH=f"{tmp}:{os.environ['PATH']}",
                       CLOUDFLARE_API_TOKEN='fixture-token', CLOUDFLARE_ACCOUNT_ID='fixture-account')
            for missing in ('CLOUDFLARE_API_TOKEN', 'CLOUDFLARE_ACCOUNT_ID', None):
                with self.subTest(missing=missing):
                    result = subprocess.run(['just', 'docs-deploy'], text=True, capture_output=True,
                                            env={k: v for k, v in env.items() if k != missing})
                    output = result.stdout + result.stderr
                    self.assertNotIn('fixture-token', output)
                    self.assertNotIn('fixture-account', output)
                    if missing:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn(missing, output)
                    else:
                        self.assertEqual(result.returncode, 0, output)
                    self.assertEqual(Path(tmp, 'npx.called').exists(), missing is None)


if __name__ == '__main__':
    unittest.main()
