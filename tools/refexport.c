/*
 * refexport - export per-function ground truth from a PUC Lua reference .so.
 *
 * For every defined STT_FUNC symbol in .text it reports:
 *   - name / start / end / size (from .symtab, so static helpers included)
 *   - strings: C strings in .rodata reachable through RIP-relative operands
 *   - callees: direct call targets that resolve to a function of this module
 *
 * The disassembly is obtained from objdump; all metadata (version, function
 * bounds) comes from the ELF file itself. Output is deterministic: functions
 * are sorted by address, string/callee lists are sorted and de-duplicated.
 *
 * Build: cc -O2 -o refexport refexport.c
 * Usage: refexport <lib.so> <out.json> [--lua-version S] [--compiler S]
 */
#define _GNU_SOURCE
#include <ctype.h>
#include <elf.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

typedef struct {
  const unsigned char *data;
  size_t size;
  const Elf64_Ehdr *eh;
  const Elf64_Shdr *sh;
  size_t shnum;
  const char *shstr;
  size_t shstr_size;
} Elf;

typedef struct {
  char **v;
  size_t n, cap;
} StrVec;

typedef struct {
  char *name;
  unsigned long long start, end;
  unsigned long long size;
  StrVec strings;
  StrVec callees;
} Func;

static void die(const char *fmt, const char *arg) {
  fprintf(stderr, "refexport: ");
  fprintf(stderr, fmt, arg);
  fputc('\n', stderr);
  exit(1);
}

static void *xmalloc(size_t n) {
  void *p = malloc(n ? n : 1);
  if (!p) die("out of memory%s", "");
  return p;
}

static void strvec_add(StrVec *sv, const char *s) {
  for (size_t i = 0; i < sv->n; i++)
    if (strcmp(sv->v[i], s) == 0) return;
  if (sv->n == sv->cap) {
    sv->cap = sv->cap ? sv->cap * 2 : 8;
    sv->v = realloc(sv->v, sv->cap * sizeof(*sv->v));
    if (!sv->v) die("out of memory%s", "");
  }
  sv->v[sv->n] = strdup(s);
  if (!sv->v[sv->n]) die("out of memory%s", "");
  sv->n++;
}

static int cmp_str(const void *a, const void *b) {
  return strcmp(*(const char *const *)a, *(const char *const *)b);
}

static int cmp_func(const void *a, const void *b) {
  const Func *fa = a, *fb = b;
  if (fa->start != fb->start) return fa->start < fb->start ? -1 : 1;
  return strcmp(fa->name, fb->name);
}

/* ---- ELF helpers ------------------------------------------------------- */

static const char *sh_name(const Elf *e, size_t idx) {
  if (idx >= e->shnum) return "";
  size_t off = e->sh[idx].sh_name;
  if (off >= e->shstr_size) return "";
  return e->shstr + off;
}

static const Elf64_Shdr *find_section(const Elf *e, const char *name) {
  for (size_t i = 0; i < e->shnum; i++)
    if (strcmp(sh_name(e, i), name) == 0) return &e->sh[i];
  return NULL;
}

static int load_elf(const char *path, Elf *e) {
  FILE *f = fopen(path, "rb");
  if (!f) {
    fprintf(stderr, "refexport: cannot open %s: %s\n", path, strerror(errno));
    return -1;
  }
  if (fseek(f, 0, SEEK_END) != 0) return -1;
  long sz = ftell(f);
  if (sz <= 0 || fseek(f, 0, SEEK_SET) != 0) return -1;
  unsigned char *buf = xmalloc((size_t)sz);
  if (fread(buf, 1, (size_t)sz, f) != (size_t)sz) return -1;
  fclose(f);
  memset(e, 0, sizeof(*e));
  e->data = buf;
  e->size = (size_t)sz;
  if (sz < (long)sizeof(Elf64_Ehdr)) die("file too small%s", "");
  e->eh = (const Elf64_Ehdr *)buf;
  if (memcmp(e->eh->e_ident, ELFMAG, SELFMAG) != 0) die("not an ELF file%s", "");
  if (e->eh->e_ident[EI_CLASS] != ELFCLASS64) die("not ELF64%s", "");
  if (e->eh->e_ident[EI_DATA] != ELFDATA2LSB) die("not little-endian%s", "");
  if (e->eh->e_shoff == 0 || e->eh->e_shentsize != sizeof(Elf64_Shdr))
    die("unsupported section header layout%s", "");
  e->sh = (const Elf64_Shdr *)(buf + e->eh->e_shoff);
  e->shnum = e->eh->e_shnum;
  if (e->shnum == 0) e->shnum = e->sh[0].sh_size;
  if (e->eh->e_shstrndx >= e->shnum) die("bad shstrndx%s", "");
  const Elf64_Shdr *str = &e->sh[e->eh->e_shstrndx];
  if (str->sh_offset + str->sh_size > e->size) die("bad shstrtab%s", "");
  e->shstr = (const char *)buf + str->sh_offset;
  e->shstr_size = str->sh_size;
  return 0;
}

/* Map a virtual address to a file offset (only for sections with contents). */
static int vaddr_to_off(const Elf *e, unsigned long long vaddr, size_t *off,
                        const Elf64_Shdr **sec) {
  for (size_t i = 0; i < e->shnum; i++) {
    const Elf64_Shdr *s = &e->sh[i];
    if (s->sh_type == SHT_NOBITS || s->sh_addr == 0) continue;
    if (vaddr >= s->sh_addr && vaddr < s->sh_addr + s->sh_size) {
      unsigned long long delta = vaddr - s->sh_addr;
      if (s->sh_offset + delta >= e->size) return 0;
      *off = (size_t)(s->sh_offset + delta);
      if (sec) *sec = s;
      return 1;
    }
  }
  return 0;
}

static int is_rodata(const Elf *e, const Elf64_Shdr *s) {
  const char *n = sh_name(e, (size_t)(s - e->sh));
  return strncmp(n, ".rodata", 7) == 0;
}

/*
 * Read the C string a RIP-relative operand points at. Only .rodata is
 * accepted, and only if the bytes form a printable ASCII C string; this
 * filters out accidental hits on jump tables or pointer tables.
 */
static const char *rodata_string(const Elf *e, unsigned long long vaddr) {
  size_t off;
  const Elf64_Shdr *s = NULL;
  if (!vaddr_to_off(e, vaddr, &off, &s) || !s || !is_rodata(e, s)) return NULL;
  size_t sec_end = (size_t)(s->sh_offset + s->sh_size);
  size_t lim = off + (sec_end - off < 4096 ? sec_end - off : 4096);
  size_t len = 0;
  while (off + len < lim && e->data[off + len] != 0) {
    unsigned char c = e->data[off + len];
    if (!(c == '\t' || c == '\n' || c == '\r' || (c >= 0x20 && c < 0x7f)))
      return NULL;
    len++;
  }
  if (off + len >= lim || len == 0) return NULL;
  return (const char *)(e->data + off);
}

/* ---- symbol table ------------------------------------------------------ */

typedef struct {
  const char *name;
  unsigned long long value, size;
} Sym;

static int is_crt_noise(const char *n) {
  static const char *skip[] = {
      "_init", "_fini", "_start", "frame_dummy", "register_tm_clones",
      "deregister_tm_clones", "__do_global_dtors_aux", "__libc_csu_init",
      "__libc_csu_fini", NULL};
  if (n[0] == '_' && n[1] == '_') return 1;
  for (int i = 0; skip[i]; i++)
    if (strcmp(n, skip[i]) == 0) return 1;
  return 0;
}

static Sym *collect_functions(const Elf *e, size_t *out_n) {
  const Elf64_Shdr *symtab = NULL, *text = find_section(e, ".text");
  if (!text) die("no .text section%s", "");
  for (size_t i = 0; i < e->shnum; i++)
    if (e->sh[i].sh_type == SHT_SYMTAB) { symtab = &e->sh[i]; break; }
  if (!symtab) die("no .symtab (was the library stripped?)%s", "");
  if (symtab->sh_link >= e->shnum) die("bad symtab string table%s", "");
  const Elf64_Shdr *strtab = &e->sh[symtab->sh_link];
  const char *strs = (const char *)e->data + strtab->sh_offset;
  size_t strsz = strtab->sh_size;
  size_t count = symtab->sh_size / sizeof(Elf64_Sym);
  const Elf64_Sym *syms = (const Elf64_Sym *)(e->data + symtab->sh_offset);
  Sym *out = xmalloc(count * sizeof(*out));
  size_t n = 0;
  for (size_t i = 0; i < count; i++) {
    const Elf64_Sym *s = &syms[i];
    if (ELF64_ST_TYPE(s->st_info) != STT_FUNC) continue;
    if (s->st_shndx == SHN_UNDEF || s->st_shndx >= e->shnum) continue;
    if (&e->sh[s->st_shndx] != text) continue;
    if (s->st_size == 0 || s->st_value == 0) continue;
    if (s->st_name >= strsz) continue;
    const char *name = strs + s->st_name;
    if (!name[0] || is_crt_noise(name)) continue;
    out[n].name = name;
    out[n].value = s->st_value;
    out[n].size = s->st_size;
    n++;
  }
  *out_n = n;
  return out;
}

/* Binary search: last function whose start <= addr. */
static Func *find_func(Func *funcs, size_t n, unsigned long long addr) {
  size_t lo = 0, hi = n;
  while (lo < hi) {
    size_t mid = (lo + hi) / 2;
    if (funcs[mid].start <= addr) lo = mid + 1;
    else hi = mid;
  }
  if (lo == 0) return NULL;
  Func *f = &funcs[lo - 1];
  return addr < f->end ? f : NULL;
}

/* ---- disassembly parsing ----------------------------------------------- */

static void parse_callee(const char *rest, Func *funcs, size_t nfuncs,
                         Func *f) {
  /* only direct calls: "call <hex> <name>" (indirect calls start with '*') */
  const char *p = rest + 4; /* past "call" */
  if (*p == 'q') p++;       /* tolerate "callq" */
  while (*p == ' ' || *p == '\t') p++;
  if (!isxdigit((unsigned char)*p)) return;
  const char *lt = strchr(p, '<');
  if (!lt) return;
  const char *gt = strchr(lt + 1, '>');
  if (!gt) return;
  char buf[512];
  size_t len = (size_t)(gt - lt - 1);
  if (len == 0 || len >= sizeof(buf)) return;
  memcpy(buf, lt + 1, len);
  buf[len] = 0;
  char *cut = strpbrk(buf, "@+");
  if (cut) *cut = 0;
  if (!buf[0]) return;
  /* map back to the canonical symbol-table name */
  for (size_t i = 0; i < nfuncs; i++)
    if (strcmp(funcs[i].name, buf) == 0) {
      strvec_add(&f->callees, funcs[i].name);
      return;
    }
}

static void parse_rip_string(const Elf *e, const char *rest, Func *f) {
  if (!strstr(rest, "(%rip)")) return;
  const char *hash = strchr(rest, '#');
  if (!hash) return;
  const char *p = hash + 1;
  while (*p == ' ' || *p == '\t') p++;
  if (p[0] == '0' && (p[1] == 'x' || p[1] == 'X')) p += 2;
  char *end = NULL;
  errno = 0;
  unsigned long long target = strtoull(p, &end, 16);
  if (errno || end == p) return;
  const char *s = rodata_string(e, target);
  if (s) strvec_add(&f->strings, s);
}

static void disassemble(const char *libpath, const Elf *e, Func *funcs,
                        size_t nfuncs) {
  char cmd[4096];
  if (strchr(libpath, '"') || strchr(libpath, '\\'))
    die("unsupported character in library path%s", "");
  snprintf(cmd, sizeof(cmd), "objdump -d --no-show-raw-insn \"%s\"", libpath);
  FILE *pp = popen(cmd, "r");
  if (!pp) die("cannot run objdump%s", "");
  char *line = NULL;
  size_t cap = 0;
  ssize_t got;
  while ((got = getline(&line, &cap, pp)) != -1) {
    (void)got;
    char *colon = strchr(line, ':');
    if (!colon) continue;
    char *endp = NULL;
    errno = 0;
    unsigned long long addr = strtoull(line, &endp, 16);
    if (errno || endp != colon) continue; /* label line, not an insn */
    char *rest = colon + 1;
    while (*rest == ' ' || *rest == '\t') rest++;
    Func *f = find_func(funcs, nfuncs, addr);
    if (!f) continue;
    if (strncmp(rest, "call", 4) == 0 &&
        (rest[4] == ' ' || rest[4] == '\t' ||
         (rest[4] == 'q' && (rest[5] == ' ' || rest[5] == '\t'))))
      parse_callee(rest, funcs, nfuncs, f);
    parse_rip_string(e, rest, f);
  }
  free(line);
  if (pclose(pp) != 0) die("objdump failed%s", "");
}

/* ---- metadata fallbacks ------------------------------------------------ */

static const char *find_symbol(const Elf *e, const char *want,
                               unsigned long long *value,
                               unsigned long long *size) {
  for (size_t i = 0; i < e->shnum; i++) {
    const Elf64_Shdr *s = &e->sh[i];
    if (s->sh_type != SHT_SYMTAB && s->sh_type != SHT_DYNSYM) continue;
    if (s->sh_link >= e->shnum) continue;
    const Elf64_Shdr *strtab = &e->sh[s->sh_link];
    const char *strs = (const char *)e->data + strtab->sh_offset;
    size_t count = s->sh_size / sizeof(Elf64_Sym);
    const Elf64_Sym *syms = (const Elf64_Sym *)(e->data + s->sh_offset);
    for (size_t j = 0; j < count; j++) {
      if (syms[j].st_name >= strtab->sh_size) continue;
      if (strcmp(strs + syms[j].st_name, want) == 0) {
        *value = syms[j].st_value;
        *size = syms[j].st_size;
        return strs + syms[j].st_name;
      }
    }
  }
  return NULL;
}

static char *derive_lua_version(const Elf *e) {
  unsigned long long v = 0, sz = 0;
  if (!find_symbol(e, "lua_ident", &v, &sz)) return NULL;
  size_t off;
  if (!vaddr_to_off(e, v, &off, NULL)) return NULL;
  if (sz == 0 || off + sz > e->size) return NULL;
  const char *s = (const char *)e->data + off;
  size_t n = strnlen(s, (size_t)sz);
  const char *p = strstr(s, "Lua 5.");
  if (!p) return NULL;
  p += 4; /* keep the leading "Lua " prefix, skip to "5.x.y" */
  size_t len = 0;
  while (p + len < s + n && p[len] != ' ' && p[len] != '\n' && p[len] != '$')
    len++;
  if (len == 0) return NULL;
  char *out = xmalloc(len + 5);
  memcpy(out, "Lua ", 4);
  memcpy(out + 4, p, len);
  out[4 + len] = 0;
  return out;
}

static char *derive_compiler(const Elf *e) {
  const Elf64_Shdr *c = find_section(e, ".comment");
  if (!c || c->sh_offset + c->sh_size > e->size) return NULL;
  const char *s = (const char *)e->data + c->sh_offset;
  size_t n = strnlen(s, c->sh_size);
  const char *p = strstr(s, "GCC: ");
  if (!p) return NULL;
  p += 5;
  if (strncmp(p, "(GNU) ", 6) == 0) p += 6;
  size_t len = 0;
  while (p + len < s + n && p[len] != ' ' && p[len] != '\n')
    len++;
  char *out = xmalloc(len + 8);
  memcpy(out, "gcc ", 4);
  memcpy(out + 4, p, len);
  out[4 + len] = 0;
  return out;
}

/* ---- JSON output ------------------------------------------------------- */

static void json_escape(FILE *o, const char *s) {
  for (const unsigned char *p = (const unsigned char *)s; *p; p++) {
    unsigned char c = *p;
    switch (c) {
      case '"': fputs("\\\"", o); break;
      case '\\': fputs("\\\\", o); break;
      case '\n': fputs("\\n", o); break;
      case '\r': fputs("\\r", o); break;
      case '\t': fputs("\\t", o); break;
      case '\b': fputs("\\b", o); break;
      case '\f': fputs("\\f", o); break;
      default:
        if (c < 0x20 || c == 0x7f) fprintf(o, "\\u%04x", c);
        else fputc(c, o);
    }
  }
}

static void json_strvec(FILE *o, const StrVec *sv) {
  fputc('[', o);
  for (size_t i = 0; i < sv->n; i++) {
    if (i) fputs(", ", o);
    fputc('"', o);
    json_escape(o, sv->v[i]);
    fputc('"', o);
  }
  fputc(']', o);
}

int main(int argc, char **argv) {
  const char *libpath = NULL, *outpath = NULL, *version = NULL,
             *compiler = NULL;
  for (int i = 1; i < argc; i++) {
    if (strcmp(argv[i], "--lua-version") == 0 && i + 1 < argc)
      version = argv[++i];
    else if (strcmp(argv[i], "--compiler") == 0 && i + 1 < argc)
      compiler = argv[++i];
    else if (!libpath)
      libpath = argv[i];
    else if (!outpath)
      outpath = argv[i];
    else
      die("unexpected argument%s", "");
  }
  if (!libpath || !outpath) {
    fprintf(stderr,
            "usage: refexport <lib.so> <out.json> "
            "[--lua-version S] [--compiler S]\n");
    return 2;
  }

  Elf e;
  if (load_elf(libpath, &e) != 0) return 1;

  size_t nsyms = 0;
  Sym *syms = collect_functions(&e, &nsyms);
  if (nsyms < 2) die("too few functions in .symtab%s", "");
  Func *funcs = xmalloc(nsyms * sizeof(*funcs));
  memset(funcs, 0, nsyms * sizeof(*funcs));
  for (size_t i = 0; i < nsyms; i++) {
    funcs[i].name = strdup(syms[i].name);
    if (!funcs[i].name) die("out of memory%s", "");
    funcs[i].start = syms[i].value;
    funcs[i].size = syms[i].size;
    funcs[i].end = syms[i].value + syms[i].size;
  }
  qsort(funcs, nsyms, sizeof(*funcs), cmp_func);

  disassemble(libpath, &e, funcs, nsyms);

  char *own_version = NULL, *own_compiler = NULL;
  if (!version) {
    own_version = derive_lua_version(&e);
    if (!own_version) die("cannot derive Lua version; pass --lua-version%s", "");
    version = own_version;
  }
  if (!compiler) {
    own_compiler = derive_compiler(&e);
    if (!own_compiler) die("cannot derive compiler; pass --compiler%s", "");
    compiler = own_compiler;
  }

  FILE *o = fopen(outpath, "wb");
  if (!o) {
    fprintf(stderr, "refexport: cannot write %s: %s\n", outpath,
            strerror(errno));
    return 1;
  }
  size_t with_strings = 0;
  for (size_t i = 0; i < nsyms; i++) {
    qsort(funcs[i].strings.v, funcs[i].strings.n,
          sizeof(*funcs[i].strings.v), cmp_str);
    qsort(funcs[i].callees.v, funcs[i].callees.n,
          sizeof(*funcs[i].callees.v), cmp_str);
    if (funcs[i].strings.n) with_strings++;
  }

  fputs("{\n  \"lua_version\": \"", o);
  json_escape(o, version);
  fputs("\",\n  \"compiler\": \"", o);
  json_escape(o, compiler);
  fputs("\",\n  \"functions\": [\n", o);
  for (size_t i = 0; i < nsyms; i++) {
    Func *f = &funcs[i];
    fprintf(o,
            "    {\"name\": \"%s\", \"start\": \"0x%llx\", \"end\": \"0x%llx\", "
            "\"size\": %llu, \"strings\": ",
            f->name, f->start, f->end, f->size);
    json_strvec(o, &f->strings);
    fputs(", \"callees\": ", o);
    json_strvec(o, &f->callees);
    fputs(i + 1 < nsyms ? "},\n" : "}\n", o);
  }
  fputs("  ]\n}\n", o);
  if (fclose(o) != 0) {
    fprintf(stderr, "refexport: write failed: %s\n", strerror(errno));
    return 1;
  }
  fprintf(stderr,
          "refexport: %zu functions (%zu with strings) -> %s\n", nsyms,
          with_strings, outpath);
  return 0;
}
