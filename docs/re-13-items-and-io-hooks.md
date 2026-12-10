目标：`/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64`（5,445,856 B，md5 `047880ee4a2bb0f2f1231a762d7a0659`）。
方法：自解析 `.eh_frame_hdr` 得到 **12,203 条 FDE 起点**（与既有结论一致），再用 `objdump -d` 的函数体逐条比对语义。
**下文所有地址都是本 build 的 RVA，只作"验证靶子"，不进签名内容。**

另外先纠一处：**`index2adr` 现在有确定地址 = `0x41fe50`**（被 43 个 Lua 区段函数直接 call；函数体就是 `test esi/esi → L->base + idx*16 → 与 L->top 比较 → 越界返回 &luaO_nilobject(0x4724e0)`）。它是 C1 那 25 条的枢纽，也是上游命名的那把锚。

---

## 1 十三条

| 名字 | 结论 | 依据（地址 + 字节/形状） | 置信度 |
|---|---|---|---|
| `lua_getfuncchunkname` | **认到** `0x4217d0` | `call 41fe50`(index2adr) → `cmpl $0x6,0x8(%r)dx`(type==LUA_TFUNCTION) → `cmpb $0x0,0xa(%rdx)`(isC，C 闭包返回 NULL) → `mov 0x20(%rdx),%rax`(cl.l.p) → `mov 0x78(%rax),%rax`(proto->source) → `lea 0x18(%rax),%rdx; test; cmovne`（source 非空则返回字符串数据指针） | 高 |
| `lua_setfuncchunkname` | **认到** `0x421770` | 同前三条守卫后：`strlen@plt`(0x3fdf0) → `call 429e50`(**luaS_newlstr**) → `mov (%rbx),%rax; mov 0x20(%rax),%rsi`(proto) → `jmp 41fdd0`(写 source 的 helper) | 高 |
| `lua_isstring` | **认到** `0x420420` | `call 41fe50` → `mov 0x8(%rax),%eax; sub $0x3,%eax; cmp $0x1,%eax; setbe` ⇒ **type ∈ {3,4}**（NUMBER/STRING），与 5.1 源码 `t==LUA_TSTRING || t==LUA_TNUMBER` 完全同构；且全区间仅此一例 | 高 |
| `lua_topointer` | **认到** `0x4207e0` | `call 41fe50` → 分支：`cmp $0x7`(USERDATA)/`cmp $0x2`(LIGHTUSERDATA) → `jmp 420790`(**尾调 lua_touserdata**)；`sub $0x5; cmp $0x1; ja` ⇒ {5,6}(TABLE/FUNCTION) 取 `(%rax)`；`cmp $0x8`(THREAD) 取指针；其余 0 | 高 |
| `lua_getinfo` | **【未找到】** | 我按 `S`/`n` 立即数与 luaO_chunkid(`[string "`@0x448692) 引用双向找，**区间内没有匹配**（`ldebug.c:232` 的 27 行体在本 build 里可能被拆/被内联进 `luaL_traceback` 一侧）。给的检索法：先定位 `luaO_chunkid`（写 `[...]` 前缀的那个），它的调用者里唯一**同时**写 `lua_Debug.source/short_src/what/currentline/namewhat` 七个字段的就是它 | — |
| `luaL_checkboolean` | **候选** `0x435590`（另一候选 `0x439f10`） | 判据应是"`call 420350`(lua_type) 后 `cmp $0x1`(LUA_TBOOLEAN) → `call 42e470`(**tag_error**) → `call 420610`(**lua_toboolean**)"。`0x435590` 同时调 tag_error 与 lua_toboolean（76 insn，tag_error 被内联展开放大）；`0x439f10`(275 insn) 是同族但更大，更像 `luaL_checkoption` 之类 | 中 |
| `luaL_optboolean` | **【待定】** | 语义 `luaL_opt(L, luaL_checkboolean, narg, def)` ⇒ 编译为 `lua_isnoneornil ? def : luaL_checkboolean`：**调用上一条候选的那个 6~10 行函数**。checkboolean 定死后，它是其调用者集合中唯一的薄封装 | 中（依赖上一条） |
| `lua_insert` | **认到** `0x420210` | 体 = `call 41fe50` → `mov -0x10(%rdx),%rcx; sub $0x10,%rdx; mov %rcx,0x10(%rdx)`（**向上搬**：`*q=*(q-1)`，q 递减）→ 末尾把 `L->top-1` 放进 p。与 5.1 `lua_insert` 的旋转语义逐条对应 | 高 |
| `lua_remove` | **认到** `0x4201c0` | 体 = `call 41fe50` → `mov (%rax),%rdx; add $0x10,%rax; mov %rdx,-0x20(%rax)`（**向下搬**：`*(p-1)=*p`，p 递增）→ `sub $0x10,%rdx; mov %rdx,0x10(%r8)`（top--）。与 `lua_remove` 一致 | 高 |
| `lua_pushlstring` | **认到** `0x4208b0` | 体 = GC 门（`cmpb $0x0,0xc0(%rdi)`）→ `call 429e50`(**luaS_newlstr**) → `mov %rax,0x0(%rbp)` + `movl $0x4,0x8(%rbp)`(tt=STRING) + `addq $0x10,0x10(%rbx)`(top++)。全区间"写 tt=4 且含一次 luaS_newlstr"的**唯一**一例 | 高 |
| `lua_error` | **候选** `0x422e70`（另 2 个：`0x4239f0`/`0x423bd0`） | 判据"`call 422ba0`(**luaG_errormsg**，`error in error handling`@0x472269 的宿主函数)"。三者都调它；`lua_error` 体最短（6 行 + api_checknelems 内联）⇒ 取 50 insn 的最小者。验证法：它的前一条必须是"取栈顶值"（`api_checknelems(L,1)` ⇒ 比 `L->top` 与 `L->base+1`），且**没有**返回值写回 | 中 |
| `lua_pushvfstring` | **【待定】** | 判据"`call 429e50`? 否 —— 它调 `luaO_pushvfstring`"。缺的是 `luaO_pushvfstring` 的地址：它是写 `%` 格式串的实现，含 `string length overflow` 一类的串。**先锚它，再取其调用者中 7 行的那一个** | — |
| `luaL_gsub` | **【待定，但有唯一指纹】** | 它的 5 条调用边在全部 API 里唯一：`luaL_buffinit` + `luaL_addlstring` + `luaL_addstring` + `luaL_pushresult` + `lua_tostring`。只要这 5 个里有任意 2 个被锚定，它就能被唯一确定（13 行、无串） | — |

### 关于"dynamic_trace 3 条"的分类纠正
`lua_error`/`lua_pushvfstring`/`luaL_gsub` **不需要运行期 trace**。它们的静态边都在（`luaG_errormsg` / `luaO_pushvfstring` / `luaL_buffinit…`），失败的唯一原因是**这些被调者本身还没被认出**（它们是 C2，微窗无串、flatten1 无物可摊）。
缺的信号不是"运行期观测"，而是 **"被调者的锚"**——即匹配必须**自底向上**（先把 `luaG_errormsg`、`luaO_pushvfstring`、`tag_error`、`luaS_newlstr`、`index2adr` 这类"叶子锚"认掉，再往上爬）。我们现在的顺序是自顶向下，所以这三条永远差一口气。

### 顺带解出的"叶子锚"（对本轮很有用，可以直接当下一层锚）
```
index2adr        0x41fe50   ← 43 个调用，C1 全体枢纽
lua_type         0x420350   ← call index2adr 后取 0x8(%rax)（TValue.tt），nilobject→-1
lua_toboolean    0x420610   ← type==0→0；type==1→取 (%rax)；否则 1
lua_touserdata   0x420790   ← type==2→(%rax)；type==7→+0x28
lua_tothread     0x4207c0   ← type==8→(%rax)
lua_iscfunction  0x420390   ← type==6 且 0xa(%rax)!=0
lua_pushvalue    0x420320   ← index2adr 结果拷到 top，top+=16
lua_pushnil      0x420840   ← tt=0, top+=16
lua_pushnumber   0x420860   ← tt=3, movsd
lua_pushinteger  0x420880   ← cvtsi2sd, tt=3
tag_error        0x42e470   ← "bad argument #%d to '%s' (%s expected, got %s)"@0x472cb1 的宿主
luaG_errormsg    0x422ba0   ← "error in error handling"@0x472269 的宿主
luaS_newlstr     0x429e50   ← pushlstring/setfield/getfield 的公共被调
luaH_next        0x42a3a0   ← "invalid key to 'next'"@0x47299e 的宿主（与既有结论一致）
```
**注**：`lua_settop = 0x420160` 这条既有结论我没有推翻，但它与 `0x4201c0/lua_remove`、`0x420210/lua_insert` 的相对位置对不上；三条我是**按函数体语义**定的，不依赖顺序，所以不受影响。

---

## 2 io_hijack 的两个签名

### a) `injector.scripts_zip`

**串确实存在**：`"DEV=databundles/scripts.zip"` 在 `.rodata` 的 **VA `0x43dc97`**（另有 `"scripts.zip %s."`@`0x43eba9`，是报错文案，不是注入点）。

**它的使用者是"数据包挂载表"**：`FUN_00153f80`（`srv64/all.c:14321`）在 `all.c:15500-15550` 连做 7 次同形调用，第 7 个正是它：
```
FUN_00424750(x, "DEV=databundles/klump.zip"        , 1)
FUN_00424750(x, "DEV=databundles/shaders.zip"      , 1)
FUN_00424750(x, "DEV=databundles/fonts.zip"        , 1)
FUN_00424750(x, "DEV=databundles/anim_dynamic.zip" , 1)
FUN_00424750(x, "DEV=databundles/bigportraits.zip" , 1)
FUN_00424750(x, "DEV=databundles/images.zip"       , 1)
FUN_00424750(x, "DEV=databundles/scripts.zip"      , 1)   ← all.c:15550
```
**上游的 pattern 语义（不是抄字节）**：`constexpr auto key = "DEV=databundles/scripts.zip"sv;` + `gum_memory_write(target_va, "DEV=databundles/script1.zip", key.size())`（`DontStarveInjector.cpp:253-265`，调用点 `:469`）——它在**签名表里存的是这个字符串常量的地址**，然后用 `gum_memory_write` **同长度原地改写**成 `script1.zip`（同样 27 字节）。
**我们的可复核线索**（三条同时成立才算命中）：
1. `.rodata` 里有且仅有 1 处 `"DEV=databundles/scripts.zip\0"`（本 build 在 `0x43dc97`）；**不要**用 `"scripts.zip %s."` 那一处；
2. 它的引用者是一个含 **≥6 个连续 `DEV=databundles/*.zip` 立即数**的函数（本 build = `FUN_00153f80`，7 个）；
3. 该调用点的第 3 实参是 `1`（`FUN_00424750(...,1)`），说明是"启用/挂载"而非"探测"。
**失败时**：`.rodata` 段要先 `mprotect(PROT_READ|PROT_WRITE)`；改写失败（页只读/长度不符）应**放弃改写并照常启动**（散包不存在时引擎会回落到 zip，功能等价，只是 io_hijack 的文件名匹配失效）。这一点与上游不同：上游是"改了就走散包"，我们必须能"不改也能跑"。

### b) io 钩子落点

**先给硬证据：io 的 `luaL_Reg` 表已经被我按名字指针反查出来了。**
- `luaopen_io` 所在函数 = **`FUN_00430c00`**（`srv64/index.tsv`：起点 `0x430c00`、206 B）；它在 `0x430c98` 与 `0x430cc8` 分别 `lea rdx,[rip+…]` 取出 **两张表**。
- **库表**（`io` 的 luaL_Reg，VA `0x51d280`）：

```
close  → 0x42fe50      input  → 0x430c40     output → 0x430c20
flush  → 0x430090      lines  → 0x430a50     read   → 0x4304f0
open   → 0x430790      type   → 0x4300c0     write  → 0x430060
```
- **file 方法表**（file 的 `__index`，VA `0x51d1e0`）：
```
close→0x42fe50  flush→0x42fef0  lines→0x42fc20  read→0x430520  seek→0x430960
setvbuf→0x42ff80  write→0x42fad0  __gc→0x42fea0  __tostring→0x42ff20
```
- 注意本 build 的 io 库**没有** `popen/tmpfile/stdin/stdout/stderr`（沙箱版），但 `.rodata` 里仍有 `popen` 串（`0x472eae`），说明是"名字在、未注册"。

**我们该在哪挂钩**：**钩 C 函数体，不要改表**。
1. `io.open` 体 = `0x430790`（17 insn，`call 41fe50` + `call 420790`(lua_touserdata) 一类，属"取参→调引擎 fopen→造 userdata"）；
2. `io.read/write/lines/close` 同上；
3. 表本身在 `.data.rel.ro`（`0x51d280`），启动时已重定位，**可以**被 `mprotect` 后改写指向我们的实现，但那样 `tostring(io.open)` 会变、且 file 方法表还有第二处一致性问题——上游正是因为这点才改成"从闭包实现指针装钩"（`InjectorFileHijack.cpp:1-9`：保留 `what="C"`、nups、tostring 不变）。
**改成什么**：在 `0x430790` 等入口装 5 字节跳转 → 我们的 C 实现；我们的实现里用 trampoline 调原生，并在 `relocations[filename]` 命中时改文件名（一层替换，`InjectorFileHijack.cpp:22-38`）。
**失败时行为**：装机失败（页不可写 / 序言不足 5 字节）⇒ **放弃该条、继续启动**，并打一条 ERROR；不能因为 io.open 装不上就整体不注入（否则 mod 全挂）。这与 #7 的"任一失败即全量回滚"不冲突：**io 钩子是我们自己的可选层，不属于 VM API 接管面**，两者要分开计成败。

---

## 3 结论（三行）

```
结论：13 条里 5 条已在二进制上认到（getfuncchunkname 0x4217d0 / setfuncchunkname 0x421770 / isstring 0x420420 /
      topointer 0x4207e0 / pushlstring 0x4208b0），size_equal 三条是**真命中**（函数体语义逐条对上，不是巧合）；
      checkboolean 拿到 2 个候选、lua_error 拿到 3 个候选，各有明确收敛判据。
适用：本 build（md5 047880ee…）；换 build 只影响地址，判据（type 范围、调用边、串）不变。
失效后：`lua_getinfo`/`lua_pushvfstring`/`luaL_gsub` 三条不要硬凑——它们的钥匙是**被调者锚**
      （luaO_chunkid / luaO_pushvfstring / luaL_buffinit），先自底向上补叶子锚，再回头收这三条。
```

## 4 给实现的两条操作建议

1. **把 `index2adr = 0x41fe50` 当作第一锚**（而不是 `lua_newstate`）：它被 43 个 API 直接调用，C1 25 条全部靠它收敛；上游把锚命名成 index2adr 不是随意选择。
2. **匹配顺序改成自底向上**：`tag_error / luaG_errormsg / luaS_newlstr / luaO_pushvfstring / index2adr`（叶子）→ `checkboolean / gsub / pushvfstring / error`（其调用者）→ 其余。按这个顺序，本轮 13 条里预计只剩 `lua_getinfo` 一条需要人工。
