// amx-compare.c: run AMX operations on made-up data on a real M1 and print a
// hash of the register file for each operation, for the comparison with
// `examples/amx_compare.rs`, which prints the same lines from the emulator.
// With the argument `faults` it prints how the cases fault that no public
// source describes. Our own program and our own data (card #2974).
//
// Build where zig is: zig cc -target aarch64-macos -O2 -o amx-compare amx-compare.c
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/ucontext.h>

typedef uint64_t u64;
#define WORD(op, imm) (0x00201000u | (op) << 5 | (imm))
#define OP(op, value)                                                          \
  do {                                                                         \
    register u64 x0 __asm__("x0") = (value);                                   \
    __asm__ volatile(".inst %c1" : : "r"(x0), "i"(WORD(op, 0)) : "memory");    \
  } while (0)
#define SET() __asm__ volatile("nop\nnop\nnop\n.inst 0x00201220" : : : "memory")
#define CLR() __asm__ volatile("nop\nnop\nnop\n.inst 0x00201221" : : : "memory")

static _Alignas(128) uint8_t file[5120];
static _Alignas(128) uint8_t buffer[384];
static u64 seed;

static u64 next(void) { // splitmix64
  u64 z = (seed += 0x9e3779b97f4a7c15u);
  z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9u;
  z = (z ^ (z >> 27)) * 0x94d049bb133111ebu;
  return z ^ (z >> 31);
}

static const uint32_t SPECIAL[16] = {
    0,          0x80000000, 0x7f800000, 0xff800000, 0x7fc00000, 1,
    0x80000001, 0x007fffff, 0x00800000, 0x7f7fffff, 0x3f800000, 0x7f800001,
    0xffc12345, 0x7c007c00, 0x7e00fc00, 0x00010001};

static u64 shaped(int flavour) {
  u64 r = next(), out = 0;
  switch (flavour) {
  case 1:
    for (int i = 0; i < 64; i += 32) {
      u64 h = r >> i & 0xffffffff;
      out |= ((h & 0x807fffff) | (126 + (h >> 23 & 3)) << 23) << i;
    }
    return out;
  case 2:
    for (int i = 0; i < 64; i += 16) {
      u64 h = r >> i & 0xffff;
      out |= ((h & 0x83ff) | (14 + (h >> 10 & 3)) << 10) << i;
    }
    return out;
  case 3:
    return (r & 0x800fffffffffffffu) | (1022 + (r >> 52 & 3)) << 52;
  case 4:
    return (u64)SPECIAL[r & 15] | (u64)SPECIAL[r >> 32 & 15] << 32;
  default:
    return r;
  }
}

static void fill(uint8_t *at, int bytes, int flavour) {
  for (int i = 0; i < bytes; i += 8) {
    u64 v = shaped(flavour);
    memcpy(at + i, &v, 8);
  }
}

static u64 at(const void *p, u64 row) { return (u64)p | row << 56 | 1ull << 62; }

static void inject(void) {
  for (u64 i = 0; i < 8; i += 2) {
    OP(0, at(file + i * 64, i));
    OP(1, at(file + 512 + i * 64, i));
  }
  for (u64 i = 0; i < 64; i += 2)
    OP(4, at(file + 1024 + i * 64, i));
}

static void capture(void) {
  for (u64 i = 0; i < 8; i += 2) {
    OP(2, at(file + i * 64, i));
    OP(3, at(file + 512 + i * 64, i));
  }
  for (u64 i = 0; i < 64; i += 2)
    OP(5, at(file + 1024 + i * 64, i));
}

static u64 hash(u64 h, const uint8_t *p, int n) {
  for (int i = 0; i < n; i += 8) {
    u64 v;
    memcpy(&v, p + i, 8);
    h = (h ^ v) * 0x100000001b3u;
    h ^= h >> 29;
  }
  return h;
}

#define CASE(n)                                                                \
  case n:                                                                      \
    OP(n, value);                                                              \
    break;
static void run(int op, u64 value) {
  switch (op) {
    CASE(0) CASE(1) CASE(2) CASE(3) CASE(4) CASE(5) CASE(6) CASE(7) CASE(8)
    CASE(9) CASE(10) CASE(11) CASE(12) CASE(13) CASE(14) CASE(15) CASE(16)
    CASE(18) CASE(19) CASE(20) CASE(21) CASE(22)
  }
}

static u64 operand(int op) {
  u64 r = next(), s = next();
  if (op < 8) {
    u64 offset = r & 0xff;
    if (r >> 62 & 1 && op < 6)
      offset &= 0x80;
    return (r & 0xffull << 56) | ((u64)buffer + offset);
  }
  // Three of four operands select an operation that exists.
  if (op >= 18 && op <= 21 && s & 3) {
    r &= ~(0xfull << 54);
    if (!(r >> 53 & 1))
      r = (r & ~(0x3full << 47)) | (s >> 8) % 13 << 47;
  }
  return r;
}

static void compare(void) {
  for (int op = 0; op < 23; op++) {
    if (op == 17)
      continue;
    for (int flavour = 0; flavour < 5; flavour++) {
      u64 h = 0xcbf29ce484222325u;
      seed = (u64)op << 8 | flavour;
      for (int round = 0; round < 500; round++) {
        fill(file, sizeof file, flavour);
        fill(buffer, sizeof buffer, flavour);
        SET();
        inject();
        for (int i = 0; i < 8; i++)
          run(op, operand(op));
        capture();
        CLR();
        h = hash(hash(h, file, sizeof file), buffer, sizeof buffer);
      }
      printf("op %d flavour %d %016llx\n", op, flavour, (unsigned long long)h);
    }
  }
}

static sigjmp_buf back;
static volatile u64 esr, far_;
static volatile int sig;
static void handler(int s, siginfo_t *info, void *context) {
  (void)info;
  ucontext_t *uc = context;
  sig = s;
  esr = uc->uc_mcontext->__es.__esr;
  far_ = uc->uc_mcontext->__es.__far;
  siglongjmp(back, 1);
}
#define TRY(name, set, code, base)                                             \
  do {                                                                         \
    if (set)                                                                   \
      SET();                                                                   \
    sig = 0;                                                                   \
    if (!sigsetjmp(back, 1)) {                                                 \
      code;                                                                    \
    }                                                                          \
    int s_ = sig;                                                              \
    if (!s_)                                                                   \
      printf("%s: no fault\n", name);                                          \
    else                                                                       \
      printf("%s: signal %d class %llx iss %llx far-base %lld\n", name, s_,    \
             (unsigned long long)(esr >> 26 & 0x3f),                           \
             (unsigned long long)(esr & 0x1ffffff),                            \
             (base) ? (long long)(far_ - (u64)(base)) : -1ll);                 \
    sig = 0;                                                                   \
    if (!sigsetjmp(back, 1)) {                                                 \
      CLR();                                                                   \
      if (!(set))                                                              \
        printf("   clr after it: no fault\n");                                 \
    } else                                                                     \
      printf("   clr after it: signal %d class %llx iss %llx\n", sig,          \
             (unsigned long long)(esr >> 26 & 0x3f),                           \
             (unsigned long long)(esr & 0x1ffffff));                           \
    fflush(stdout);                                                            \
  } while (0)

static void faults(void) {
  struct sigaction sa = {0};
  sa.sa_sigaction = handler;
  sa.sa_flags = SA_SIGINFO;
  sigaction(SIGILL, &sa, 0);
  sigaction(SIGBUS, &sa, 0);
  sigaction(SIGSEGV, &sa, 0);
  sigaction(SIGTRAP, &sa, 0);
  // Two pages, the second without access; and one that is read-only.
  uint8_t *two = mmap(0, 0x8000, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE, -1, 0);
  mprotect(two + 0x4000, 0x4000, PROT_NONE);
  uint8_t *ro = mmap(0, 0x4000, PROT_READ, MAP_ANON | MAP_PRIVATE, -1, 0);
  TRY("fma32 without set", 0, OP(12, 0), 0);
  TRY("ldx without set", 0, OP(0, (u64)buffer), 0);
  TRY("fma32 with set", 1, OP(12, 0), 0);
  TRY("set while set", 1, SET(), 0);
  TRY("operation 17, immediate 2", 1, __asm__ volatile(".inst 0x00201222"), 0);
  TRY("operation 17, immediate 31", 1, __asm__ volatile(".inst 0x0020123f"), 0);
  TRY("operation 17, immediate 2, without set", 0, __asm__ volatile(".inst 0x00201222"), 0);
  TRY("operation 23", 1, OP(23, 0), 0);
  TRY("operation 23 without set", 0, OP(23, 0), 0);
  TRY("operation 31", 1, OP(31, 0), 0);
  TRY("fma32 without set, after a set", 0, OP(12, 0), 0);
  TRY("ldx without set, after a set", 0, OP(0, (u64)buffer), 0);
  TRY("ldx pair at 64 without set, after a set", 0, OP(0, (u64)buffer + 64 | 1ull << 62), 0);
  TRY("ldx at 1", 1, OP(0, (u64)buffer + 1), 0);
  TRY("ldx pair at 64", 1, OP(0, (u64)buffer + 64 | 1ull << 62), buffer);
  TRY("ldx pair at 1", 1, OP(0, (u64)buffer + 1 | 1ull << 62), buffer);
  TRY("stz pair at 64", 1, OP(5, (u64)buffer + 64 | 1ull << 62), buffer);
  TRY("ldzi with bit 62 at 64", 1, OP(6, (u64)buffer + 64 | 1ull << 62), buffer);
  memset(two, 0x55, 0x4000);
  TRY("ldx over the end, 16 bytes in", 1, OP(0, (u64)two + 0x3ff0), two + 0x4000);
  TRY("stx over the end, 16 bytes in", 1, OP(2, (u64)two + 0x3ff0), two + 0x4000);
  int kept = 1;
  for (int i = 0x3ff0; i < 0x4000; i++)
    kept &= two[i] == 0x55;
  printf("the bytes before the end after the stx: %s\n", kept ? "kept" : "written");
  TRY("ldx past the end by 8", 1, OP(0, (u64)two + 0x4008), two + 0x4000);
  TRY("stx to a read-only page at 8", 1, OP(2, (u64)ro + 8), ro);
  TRY("ldx with the top byte bits 63 and 59 set", 1, OP(0, (u64)buffer | 1ull << 63 | 1ull << 59), 0);
  TRY("ldx with address bit 55 set", 1, OP(0, (u64)buffer | 1ull << 55), 0);
}

int main(int argc, char **argv) {
  if (argc > 1 && !strcmp(argv[1], "faults")) {
    faults();
    return 0;
  }
  if (argc > 1 && !strcmp(argv[1], "fpcr")) { // another rounding, FZ, FZ16
    u64 fpcr = 2ull << 22 | 1ull << 24 | 1ull << 19;
    __asm__ volatile("msr fpcr, %0" : : "r"(fpcr));
  }
  compare();
  return 0;
}
