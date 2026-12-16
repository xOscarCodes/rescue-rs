"""Regenerate the optional PhotoRec discovery catalogue on Linux using GCC.

Run with the path of a trusted cgsecurity/testdisk checkout at the revision
listed in NOTICE. Only the signature registration callbacks run. No native
code or network access is required by the resulting Rust application.
"""
from pathlib import Path
import json
import subprocess
import sys
import tempfile

source = Path(sys.argv[1]).resolve()/'src'
header = '''
#include <stdio.h>
#include <time.h>
#include <stdint.h>
#include "types.h"
#include "filegen.h"
void emit(const char*,unsigned,const void*,unsigned,file_stat_t*);
#define register_header_check(o,b,l,f,s) emit(__FILE__ ":" #f,o,b,l,s)
'''
probe = '''
extern file_enable_t array_file_enable[];
const file_hint_t file_hint_sig={0};
void emit(const char *src,unsigned o,const void *p,unsigned n,file_stat_t *s) {
  const file_hint_t *h=s->file_hint;
  if(!p) return;
  printf("%u %u %llu ",h->recover,h->enable_by_default,(unsigned long long)h->max_filesize);
  printf("%s\\t%s\\t%u\\t",src,h->extension,o);
  for (unsigned i=0; i<n; i++) printf("%02x",((const unsigned char*)p)[i]);
  printf("\\t%s\\n",h->description);
}
int main(void){
 for(file_enable_t *e=array_file_enable;e->file_hint;++e) {
   file_stat_t s={.file_hint=e->file_hint};
   if(s.file_hint->register_header_check) (s.file_hint->register_header_check)(&s);
 }
 return 0;
}
'''
features = "TIME_H SYS_TIME_H STDINT_H INTTYPES_H SYS_TYPES_H STRING_H STDLIB_H UNISTD_H STRINGS_H LOCALTIME_R GMTIME_R FSEEKO STRPTIME"
with tempfile.TemporaryDirectory() as tmp:
    d = Path(tmp)
    (d/'hooks.h').write_text(header)
    (d/'probe.c').write_text(probe)
    files=sorted(p.name for p in source.glob('file_*.c') if p.name not in {'file_template.c','file_sig.c'})
    subprocess.run(['gcc','-I.','-include',d/'hooks.h','-D_GNU_SOURCE',
        *['-DHAVE_'+f for f in features.split()],'-O1','-ffunction-sections','-fdata-sections',
        '-Wl,--gc-sections',*files,d/'probe.c','-o',d/'probe'],cwd=source,check=True)
    rows=subprocess.check_output([d/'probe']).decode(errors='replace').splitlines()
# File extensions are labels, never image-provided path components. Several
# PhotoRec selectors are patterns, case variants or aliases of the same reader.
aliases = {"cp_": "cp", "gm*": "gm", "tx?": "fasttxt", "DS_Store": "dsstore",
           "mov/mdat": "mdat", "mov": "mp4"}
result = []
for line in rows:
    recover, enabled, maximum, fields = line.split(" ", 3)
    registration, ext, offset, magic, desc = fields.split("\t", 4)
    src, callback = registration.split(":")
    key = aliases.get(ext, ext.lower())
    assert key.isascii() and key.isalnum() and 1 <= len(key) <= 16
    callback = callback.removeprefix("&").removeprefix("header_check_")
    result.append(dict(key=key, offset=int(offset), hex=magic, description=desc,
                       source=src, callback=callback, hint=ext, recover=recover=="1",
                       default=enabled=="1", maximum=int(maximum)))
target = Path(__file__).resolve().parents[1] / "src" / "signatures.json"
target.write_text("[\n" + ",\n".join(json.dumps(x, ensure_ascii=False) for x in result)
                  + "\n]\n", encoding="utf8")
print(len(result), "registrations,", len({r["key"] for r in result if r["recover"]}),
      "canonical recovery keys")
