# io_hijack 线索（只入库，不实现 hijack）

所有地址是本 build 的验证靶子，不属于签名内容。

## injector.scripts_zip

三条判据（全部成立才算命中）：

1. `.rodata` 有且仅有 1 处 `"DEV=databundles/scripts.zip\0"`。
   实测：1 处，VA/file_off `0x43dc87`；`"scripts.zip %s."` 另一处不参与。
2. 引用者函数含 ≥6 个 `DEV=databundles/*.zip` 字符串引用。
   实测：引用点 `0x54b2e`，所在 FDE 函数 `0x53f80..0x56a59`（size `0x2ad9`）；
   同函数引用 7 个 bundle 串：
   ```
   0x43dc1c klump.zip
   0x43dc36 shaders.zip
   0x43dc52 fonts.zip
   0x43dc6c images.zip
   0x43dc87 scripts.zip
   0x43ea98 anim_dynamic.zip
   0x43eaf8 bigportraits.zip
   ```
   （分析师文字里的 `0x43dc97` / `FUN_00153f80` 与实测差 0x10 / 0x100000，判据不变。）
3. 该调用点第 3 实参为 1（挂载而非探测）。
   实测：`0x54b29 mov edx,0x1` → `0x54b2e lea rsi,[0x43dc87]` → `0x54b35 call ...(rdi, rsi, edx)`。

失败行为：先 `mprotect(PROT_READ|PROT_WRITE)`；改写失败则放弃并照常启动（不阻断注入）。

## io 表

`luaopen_io` 实测 = `0x430c60..0x430db7`（206 B）；`0x430c98 lea rdx,[0x51d1e0]`、
`0x430cc8 lea rdx,[0x51d280]` 取出两张 `luaL_Reg` 表。

### io 库表 `0x51d280`

```
close  -> 0x42fe50
flush  -> 0x430090
input  -> 0x430c40
lines  -> 0x430a50
open   -> 0x430790
output -> 0x430c20
read   -> 0x4304f0
type   -> 0x4300c0
write  -> 0x430060
```

### file 方法表（`__index`）`0x51d1e0`

```
close      -> 0x42fe50
flush      -> 0x42fef0
lines      -> 0x42fc20
read       -> 0x430520
seek       -> 0x430960
setvbuf    -> 0x42ff80
write      -> 0x42fad0
__gc       -> 0x42fea0
__tostring -> 0x42ff20
```

沙箱版确认：两张表没有 `popen` / `tmpfile` / `stdin` / `stdout` / `stderr`；
`.rodata` 仍有 `popen` 串，但未注册。

挂钩建议（本单不实现）：钩 C 函数体（如 io.open `0x430790`），不改表，保留 C 闭包 what/nups/tostring 语义。
