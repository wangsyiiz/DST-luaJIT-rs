# DEPRECATED reference artifacts

These files are superseded and must not be used for matching.

- `liblua51ref.so` / `ref-functions.json`: built with **GCC 16.2.1** from the
  Klei-patched tree formerly vendored at `vendor/lua-5.1.5` (upstream's
  `lua51original`, not lua.org stock 5.1.5).
- Why deprecated: the target binary's `.comment` is Ubuntu **GCC 9.4.0**;
  compiler-version codegen dominates byte matching. With the GCC 16 build the
  short-body prototype scored 19/104 APIs, C2 10/31, regressions 0/7 versus
  82/104, 25/31, 6/7 with a GCC 9.4 build of the same patched source.
- Replacement: `../liblua51ref-gcc9.so` + `../ref-functions-gcc9.json`, built
  from the official lua.org 5.1.5 tarball with GCC 9.4.0. See
  `../PROVENANCE.md`.

The files are kept only for historical comparison; they are not referenced by
`tools/shortbody` any more.
