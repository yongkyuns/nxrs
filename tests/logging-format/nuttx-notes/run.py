#!/usr/bin/env python3
"""Compile the pinned NuttX note printf encoder with host-only capture stubs.

This tests source behavior and wire values; it does not measure firmware costs,
NuttX scheduling, /dev/note/ram, or target ABI. No NuttX source is modified.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys


PIN = "4268617f28ad0ed7e900a081ea1b33c9347458b3"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def block(text, start):
    first = text.index(start)
    opening = text.index("{", first)
    depth = 1
    pos = opening + 1
    while depth:
        depth += (text[pos] == "{") - (text[pos] == "}")
        pos += 1
    return text[first:pos]


PRELUDE = r'''
#include <assert.h>
#include <inttypes.h>
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <time.h>
#define FAR
#define CONFIG_HAVE_DOUBLE 1
#define CONFIG_DRIVERS_NOTE_STRIP_FORMAT 1
#define begin_packed_struct
#define end_packed_struct __attribute__((packed))
#define locate_data(n) __attribute__((section(n)))
#define object_size(o,t) __builtin_object_size(o,t)
#define static_assert _Static_assert
struct tcb_s { int unused; };
struct note_driver_s { struct { void *add; } *ops; };
static struct { void *add; } enabled_ops = {(void *)1};
static struct note_driver_s enabled = {(void *)&enabled_ops};
static struct note_driver_s *g_note_drivers[] = {&enabled, NULL};
static struct tcb_s task;
static struct tcb_s *this_task(void) { return &task; }
static int note_isenabled_dump(struct note_driver_s *drv, uint32_t tag)
{ (void)drv; (void)tag; return 1; }
static int note_vprintf(struct note_driver_s *drv, uintptr_t ip,
                       const char *fmt, va_list va)
{ (void)drv; (void)ip; (void)fmt; (void)va; return 0; }
#define strlcpy fixture_strlcpy
static size_t fixture_strlcpy(char *dst, const char *src, size_t size)
{
  size_t len = strlen(src);
  if (size) { size_t n = len < size - 1 ? len : size - 1;
              memcpy(dst, src, n); dst[n] = 0; }
  return len;
}
static unsigned char captured[512];
static size_t captured_len;
static void note_add(struct note_driver_s *drv, const void *p, size_t len)
{ (void)drv; assert(len <= sizeof(captured));
  memcpy(captured, p, len); captured_len = len; }
'''


HELPERS = r'''
static void note_common(struct tcb_s *tcb, struct note_common_s *out,
                        uint8_t length, uint8_t type)
{ (void)tcb; out->nc_length=length; out->nc_type=type;
  out->nc_priority=100; out->nc_cpu=0; out->nc_pid=7;
  out->nc_systime=123456; }
void sched_note_vprintf_ip(uint32_t, uintptr_t, const char *, uint32_t, va_list *);
void sched_note_printf_ip(uint32_t tag, uintptr_t ip, const char *fmt,
                          uint32_t type, ...)
{ va_list ap; va_start(ap,type); sched_note_vprintf_ip(tag,ip,fmt,type,&ap);
  va_end(ap); }
static void emit(const char *fmt, uint32_t types, ...)
{ va_list ap; va_start(ap,types); sched_note_vprintf_ip(NOTE_TAG_LOG_INFO,0x1234,fmt,types,&ap);
  va_end(ap); }
static void dump(const char *name)
{
  printf("record %s ",name);
  for (size_t i=0; i<captured_len; ++i) printf("%02x",captured[i]);
  putchar('\n');
}
'''


MAIN = r'''
__attribute__((noinline)) static int unknown_string_type(const char *value)
{ return NOTE_PRINTF_ARG_TYPE(value); }
int main(int argc, char **argv)
{
  if (argc > 1 && strcmp(argv[1], "precision-nonterminated") == 0)
    {
      char text[3] = {'a','b','c'};
      emit("%.*s",0,3,text);
      return 0;
    }
  if (argc > 1 && strcmp(argv[1], "format-unmapped") == 0)
    {
      emit((const char *)(uintptr_t)1,0);
      return 0;
    }
  printf("layout {\"record_base\":%zu,\"data_offset\":%zu,"
         "\"tag_offset\":%zu,\"type_offset\":%zu,"
         "\"int_size\":%zu,\"long_long_size\":%zu,"
         "\"double_size\":%zu,\"pointer_size\":%zu,"
         "\"clock_size\":%zu}\n",
         SIZEOF_NOTE_PRINTF(0),offsetof(struct note_printf_s,npt_data),
         offsetof(struct note_printf_s,npt_tag),
         offsetof(struct note_printf_s,npt_type),sizeof(int),sizeof(long long),
         sizeof(double),sizeof(void *),sizeof(clock_t));
  emit("link online",0); dump("static");
  emit("seq=%u sat=%u rssi=%d uptime=%llu",0,
       (unsigned)42,(unsigned)12,-73,10000000001ULL); dump("scalar");
  emit("lat=%.6g hdop=%.2g",0,43.6426,(double)(float)0.85); dump("float");
  emit("state=Online { attempts: %u, registered: %s }",0,
       (unsigned)3,"true"); dump("enum");
  char dynamic[16]; strcpy(dynamic,"net-ready");
  emit("tag=%s",0,dynamic); dump("dynamic");
  memset(dynamic,'x',9);
  dump("dynamic_after_source_mutation");
  emit("value=%s",0,"left%right"); dump("percent");
  emit("prefix=%.*s",0,3,"abcdef"); dump("precision_terminated");
  emit("u32=%u i32=%d u64=%llu f64=%f text=%s",
       (5u<<28) | (NOTE_PRINTF_UINT64<<4) | (NOTE_PRINTF_DOUBLE<<6) |
       (NOTE_PRINTF_STRING<<8),42u,-73,10000000001ULL,0.85,"net-ready");
  dump("typed");
  printf("type_unknown_string %d\n",unknown_string_type(argv[0]));
  printf("type_known_string %d\n",NOTE_PRINTF_ARG_TYPE("net-ready"));
  char long_text[401]; memset(long_text,'z',400); long_text[400]=0;
  emit("%s",0,long_text); dump("oversize");
  return 0;
}
'''


def run(args, **kwargs):
    env = dict(os.environ)
    # The execution host is traced. LeakSanitizer cannot run under ptrace;
    # ASan access checking and nonrecovering UBSan remain enabled.
    env["ASAN_OPTIONS"] = "detect_leaks=0"
    return subprocess.run(args, text=True, capture_output=True, env=env, **kwargs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--nuttx", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--cc", default="cc")
    args = parser.parse_args()
    src = args.nuttx.resolve()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    revision = run(["git","-C",str(src),"rev-parse","HEAD"]).stdout.strip()
    if revision != PIN:
        raise RuntimeError(f"expected pinned revision {PIN}, got {revision}")
    source_paths = ["drivers/note/note_driver.c", "include/nuttx/sched_note.h",
                    "include/nuttx/macro.h"]
    files = {p: (src/p).read_bytes() for p in source_paths}
    for p, data in files.items():
        committed = subprocess.check_output(["git","-C",str(src),"show",f"{PIN}:{p}"])
        if committed != data:
            raise RuntimeError(f"working source differs from pin: {p}")
    header = files[source_paths[1]].decode()
    encoder = block(files[source_paths[0]].decode(), "void sched_note_vprintf_ip(")
    macros = header[header.index("#define NOTE_PRINTF_UINT32"):header.index("#define SCHED_NOTE_IP")]
    structs = "\n".join(block(header,name) + ";" for name in
                         ["enum note_type_e\n", "enum note_tag_e\n",
                          "struct note_common_s\n", "struct note_printf_s\n"])
    size_macro = header[header.index("#define SIZEOF_NOTE_PRINTF"):header.index("struct note_event_s")]
    macro_header = out / "macro.h"
    macro_header.write_bytes(files[source_paths[2]])
    base = '\n'.join([PRELUDE, '#include "macro.h"', macros, structs,
                      size_macro, HELPERS, encoder])
    c_source = out/"encoder.c"
    c_source.write_text(base + MAIN)
    exe = out/"encoder"
    command = [args.cc,"-std=gnu11","-O1","-g","-Wall","-Wextra",
               "-fsanitize=address,undefined","-fno-sanitize-recover=all",
               "-fno-omit-frame-pointer","-fno-pie","-no-pie",str(c_source),"-o",str(exe)]
    compilation = run(command)
    (out/"build.log").write_text(compilation.stdout + compilation.stderr)
    compilation.check_returncode()
    execution = run([str(exe)])
    (out/"capture.log").write_text(execution.stdout + execution.stderr)
    execution.check_returncode()
    lines = execution.stdout.splitlines()
    layout = json.loads(next(l[7:] for l in lines if l.startswith("layout ")))
    records = {name:bytes.fromhex(data) for _,name,data in
               (l.split() for l in lines if l.startswith("record "))}
    def body(name): return records[name][layout["data_offset"]:]
    endian = "<" if sys.byteorder == "little" else ">"
    assert struct.unpack_from(endian+"IIiQ",body("scalar")) == (42,12,-73,10000000001)
    lat,hdop = struct.unpack_from(endian+"dd",body("float"))
    assert lat == 43.6426
    assert hdop == struct.unpack("f",struct.pack("f",0.85))[0]
    assert struct.unpack_from(endian+"I",body("enum"))[0] == 3
    assert body("enum")[4:].split(b"\0")[0] == b"true"
    assert body("dynamic").split(b"\0")[0] == b"net-ready"
    assert records["dynamic"] == records["dynamic_after_source_mutation"]
    assert body("percent").split(b"\0")[0] == b"left%right"
    assert struct.unpack_from(endian+"i",body("precision_terminated"))[0] == 3
    assert body("precision_terminated")[4:].split(b"\0")[0] == b"abcdef"
    assert struct.unpack_from(endian+"IiQd",body("typed")) == (42,-73,10000000001,0.85)
    assert body("typed")[24:].split(b"\0")[0] == b"net-ready"
    assert len(records["static"]) == layout["record_base"]
    assert len(records["oversize"]) == 256 and records["oversize"][0] == 0
    for name,data in records.items():
        if name != "oversize": assert data[0] == len(data), name
        (out/f"{name}.bin").write_bytes(data)
    controls = {}
    for name, expected in [("precision-nonterminated","stack-buffer-overflow"),
                           ("format-unmapped","AddressSanitizer")]:
        trial = run([str(exe),name])
        (out/f"{name}.log").write_text(trial.stdout + trial.stderr)
        assert trial.returncode != 0 and expected in trial.stderr, (name,trial.returncode,trial.stderr)
        controls[name] = {"returncode":trial.returncode,"diagnostic":expected}
    # Compile/run the actual stripped macro's no-argument use independently.
    # A zero type word selects the runtime format parsing path even though the
    # literal has been placed in .printf_format.
    full_macros = header[header.index("#define SCHED_NOTE_IP"):header.index("#define sched_note_begin(")]
    noargs = out/"stripped-noargs.c"
    noargs.write_text(base + '\n' + full_macros + '\nint main(void) { sched_note_printf(NOTE_TAG_LOG_INFO,"link online"); dump("noargs"); return 0; }\n')
    noargs_exe = out/"stripped-noargs"
    compile_control = run([args.cc,"-std=gnu11","-O1",str(noargs),"-o",str(noargs_exe)])
    (out/"stripped-noargs.log").write_text(compile_control.stdout + compile_control.stderr)
    compile_control.check_returncode()
    macro_run = run([str(noargs_exe)])
    macro_run.check_returncode()
    (out/"stripped-noargs-capture.log").write_text(macro_run.stdout+macro_run.stderr)
    macro_data = bytes.fromhex(macro_run.stdout.strip().split()[2])
    type_word = struct.unpack_from(endian+"I",macro_data,layout["type_offset"])[0]
    assert type_word == 0
    controls["stripped_noargs_compile_and_run"] = {"returncode":macro_run.returncode,"type_word":type_word}
    known = int(next(l.split()[1] for l in lines if l.startswith("type_known_string")))
    unknown = int(next(l.split()[1] for l in lines if l.startswith("type_unknown_string")))
    assert known == 3 and unknown in (0,1)
    controls["unknown_string_type"] = {"known":known,"unknown":unknown,
                                       "expected_string_type":3}
    results = {"scope":"host execution of the exact pinned note printf encoder, with scheduler/driver capture stubs; not target ABI or performance",
               "nuttx_revision":PIN,"source_sha256":{p:sha(d) for p,d in files.items()},
               "compiler":run([args.cc,"--version"]).stdout.splitlines()[0],
               "command":command,"layout":layout,"byteorder":sys.byteorder,
               "decoded":{"scalar":{"seq":42,"sat":12,"rssi":-73,"uptime":10000000001},
                          "float":{"lat":lat,"hdop_from_f32":hdop},
                          "enum":{"attempts":3,"registered":True},"dynamic":"net-ready"},
               "semantic_messages":["link online", "seq=42 sat=12 rssi=-73 uptime=10000000001",
                                    f"lat={lat:.6g} hdop={hdop:.2g}",
                                    "state=Online { attempts: 3, registered: true }", "tag=net-ready"],
               "record_bytes":{n:len(d) for n,d in records.items()},
               "record_sha256":{n:sha(d) for n,d in records.items()},
               "controls":controls,"all_expected_results_observed":True}
    (out/"results.json").write_text(json.dumps(results,indent=2)+"\n")
    print(json.dumps(results,indent=2))


if __name__ == "__main__":
    main()
