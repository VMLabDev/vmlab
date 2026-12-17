// Exercise install.cpp's start_console with distinct handles for each resource.
#include <cassert>
#include <cstdio>
#include <cwchar>

using DWORD = unsigned;
using BOOL = bool;
using HANDLE = void*;
struct STARTUPINFOW { DWORD cb; wchar_t* lpDesktop; };
struct PROCESS_INFORMATION { HANDLE hThread, hProcess; };
constexpr DWORD ERROR_SUCCESS = 0, ERROR_NO_TOKEN = 1008, ERROR_NO_SUCH_LOGON_SESSION = 1312,
                ERROR_BUFFER_OVERFLOW = 111, CREATE_NO_WINDOW = 1, CREATE_UNICODE_ENVIRONMENT = 2;
constexpr bool FALSE = false;
#define ARRAYSIZE(a) (sizeof(a) / sizeof(*a))

int user, env, thread, process;
enum Failure { none, disconnected, signed_out, denied, environment, launch };
Failure failure;
unsigned closes, releases, launches;
DWORD WTSGetActiveConsoleSessionId() { return failure == disconnected ? 0xffffffff : 7; }
DWORD GetLastError() { return failure == signed_out ? ERROR_NO_TOKEN : 5; }
DWORD GetModuleFileNameW(HANDLE, wchar_t* path, DWORD) { *path = 0; return 1; }
int swprintf_s(wchar_t*, const wchar_t*, const wchar_t*, const wchar_t*) { return 1; }
BOOL WTSQueryUserToken(DWORD session, HANDLE* token) {
    assert(session == 7);
    if (failure == signed_out || failure == denied) return false;
    *token = &user;
    return true;
}
BOOL CreateEnvironmentBlock(void** block, HANDLE token, BOOL inherit) {
    assert(token == &user && !inherit);
    if (failure == environment) return false;
    *block = &env;
    return true;
}
BOOL CreateProcessAsUserW(HANDLE token, wchar_t*, wchar_t*, void*, void*, BOOL inherit,
                          DWORD flags, void* block, void*, STARTUPINFOW* startup,
                          PROCESS_INFORMATION* info) {
    assert(token == &user && block == &env && !inherit && (flags & CREATE_UNICODE_ENVIRONMENT));
    assert(std::wcscmp(startup->lpDesktop, L"winsta0\\default") == 0);
    ++launches;
    if (failure == launch) return false;
    *info = {&thread, &process};
    return true;
}
void DestroyEnvironmentBlock(void* block) { assert(block == &env); ++releases; }
void CloseHandle(HANDLE h) { assert(h == &user || h == &thread); ++closes; }

#include "launch.inc"

int main() {
    HANDLE child = nullptr;
    failure = disconnected;
    assert(start_console(L"--watch stop", child) == ERROR_NO_SUCH_LOGON_SESSION);
    failure = signed_out;
    assert(start_console(L"--watch stop", child) == ERROR_NO_SUCH_LOGON_SESSION);
    failure = denied;
    assert(start_console(L"--activate", child) == 5);
    assert(!child && !closes && !launches && !releases);
    failure = environment;
    assert(start_console(L"--activate", child) == 5);
    assert(!child && closes == 1 && !launches && !releases);
    failure = launch;
    assert(start_console(L"--activate", child) == 5);
    assert(!child && closes == 2 && launches == 1 && releases == 1);
    failure = none;
    assert(start_console(L"--watch stop", child) == ERROR_SUCCESS);
    assert(child == &process && closes == 4 && launches == 2 && releases == 2);
}
