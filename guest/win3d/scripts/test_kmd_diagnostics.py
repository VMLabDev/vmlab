"""Exercise the diagnostic patch against the escape bodies in the series."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from test_kmd_submit_bounds import compiler, header_from_patch

KMD = Path(__file__).resolve().parents[1] / 'patches/kmd'
PATCH = 'kmd-restrict-diagnostics.patch'


def additions(name):
    text = (KMD / name).read_text().split('@@ NTSTATUS VioGpuAdapter::Escape', 1)[1]
    return '\n'.join(line[1:] for line in text.split('@@', 1)[0].splitlines()
                     if line.startswith('+')) + '\n'


class Diagnostics(unittest.TestCase):
    def test_all_diagnostics_check_before_access(self):
        body = additions('kmd-recover-from-timeouts.patch')
        flip = additions('kmd-flip-trace-build.patch')
        pos = body.rindex('    if (pEscape->pPrivateDriverData &&')
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / 'viogpu/viogpu3d/viogpu_adapter.cpp'
            src.parent.mkdir(parents=True)
            src.write_text('Filler\n' * 1420 + '\n    VIOGPU_ASSERT(pEscape != NULL);\n\n'
                           + body[:pos] + flip + body[pos:])
            if PATCH in (KMD / 'series').read_text().splitlines():
                subprocess.run(['patch', '-p1', '--fuzz=0', '--batch'], cwd=tmp,
                               input=(KMD / PATCH).read_bytes(), check=True)
            for magic in ('58', '44', '46', '53'):
                with self.subTest(magic=magic):
                    self.assertRegex(src.read_text(), rf'== 0x564754{magic}\)\s*\{{\s*'
                                     r'if \(!VioGpuDiagnosticCaller\(\)\)\s*return STATUS_ACCESS_DENIED;')

    def test_effective_token(self):
        cxx = compiler()
        if not cxx:
            self.skipTest('no C++ compiler')
        code = header_from_patch((KMD / PATCH).read_text(), 'viogpu/viogpu3d/diagnostic.cpp')
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'ntifs.h').write_text("""
#include <cassert>
constexpr int SecurityImpersonation = 2;
struct SECURITY_SUBJECT_CONTEXT { bool *ClientToken; int ImpersonationLevel; bool primary; };
SECURITY_SUBJECT_CONTEXT caller;
int state;
void SeCaptureSubjectContext(SECURITY_SUBJECT_CONTEXT *s) { assert(state == 0); *s = caller; state++; }
void SeLockSubjectContext(SECURITY_SUBJECT_CONTEXT *) { assert(state == 1); state++; }
bool *SeQuerySubjectContextToken(SECURITY_SUBJECT_CONTEXT *s) {
    assert(state == 2);
    return s->ClientToken ? s->ClientToken : &s->primary;
}
bool SeTokenIsAdmin(bool *token) { return *token; }
void SeUnlockSubjectContext(SECURITY_SUBJECT_CONTEXT *) { assert(state == 2); state--; }
void SeReleaseSubjectContext(SECURITY_SUBJECT_CONTEXT *) { assert(state == 1); state--; }
""")
            code += """
int main() {
    assert(!VioGpuDiagnosticCaller());
    caller.primary = true;
    assert(VioGpuDiagnosticCaller());
    bool client = false;
    caller.ClientToken = &client;
    caller.ImpersonationLevel = SecurityImpersonation;
    assert(!VioGpuDiagnosticCaller());
    client = true;
    assert(VioGpuDiagnosticCaller());
    caller.ImpersonationLevel = 1;
    assert(!VioGpuDiagnosticCaller());
    assert(state == 0);
}
"""
            exe = root / 'test'
            subprocess.run([cxx, '-std=c++17', '-I', tmp, '-x', 'c++', '-', '-o', exe],
                           input=code, text=True, check=True)
            subprocess.run([exe], check=True)
