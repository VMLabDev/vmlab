/* Host types and library calls for the JSON section of VmlabAgt.HC. */
#include <assert.h>
#include <stdint.h>
#include <string.h>

typedef int64_t I64;
typedef unsigned char U8;
typedef int Bool;
typedef struct CVaTok CVaTok;
#define VA_MAX_TOK 256
#define TRUE 1
#define FALSE 0
#define StrLen(s) strlen((char *)(s))
#define MemCmp memcmp
#include "parser.h"

#define PARSE(s) VaJsonParse((U8 *)(s), sizeof(s) - 1)

int main(void)
{
    U8 out[8];
    assert(PARSE("\"\\b\\f\\u001b\\u0041\\u007F\\u0080\\u0141\"") == 1);
    assert(VaStr(0, out, sizeof(out)) == 7);
    assert(!memcmp(out, "\b\f\x1b" "A\x7f??", sizeof(out)));
    assert(VaStr(0, out, sizeof(out) - 1) < 0);
    assert(PARSE("\"\\u0000\"") < 0);
    assert(PARSE("\"\\u00xz\"") < 0);
    assert(PARSE("\"\\u12") < 0);

    assert(PARSE("{\"cmd\":\"ping\"} \t\r\n") == 3);
    assert(PARSE("{\"cmd\":\"ping\"} garbage") < 0);
    assert(PARSE("{}{}") < 0);
    assert(PARSE("{}\0") < 0);
    return 0;
}
