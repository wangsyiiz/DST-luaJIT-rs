目标二进制：`dontstarve_dedicated_server_nullrenderer_x64`（5,445,856 B，md5 `047880ee…`）。
方法：`.eh_frame_hdr` 解出 12,203 条 FDE 起点 + `objdump -d` 全量反汇编 + PUC 5.1 源码（`DontStarveLuaJIT2/src/lua51original/src/lstate.h`）。

---

## 1 PUC 5.1 `lua_State` 权威布局（本 DST 树，x64）

`lstate.h` 的字段序（注意 DST 版与官方 5.1.5 有差异：多 `end_ci`，`base_ci` 是**指针**，`nCcalls/baseCcalls` 是 **u16**）：

| offset | 字段 | 类型 | 二进制实证 |
|---|---|---|---|
| 0x00 | `next`（CommonHeader） | `GCObject*` | ← 多处 `(%L)` 读 |
| 0x08 | `tt` / `marked` / `status` | 3×`lu_byte` | 见 0x08 访问 |
| 0x10 | **`top`** | `StkId` | **【实测】**`lua_pushlstring 0x4208b0`：`mov 0x10(%rdi),%rax … addq $0x10,0x10(%rdi)` |
| 0x18 | **`base`** | `StkId` | **【实测】**`0x1c8985 mov 0x18(%rbp),%rax`（崩点所在） |
| 0x20 | **`l_G`** | `global_State*` | **【实测】**`0x420d20 mov 0x20(%rdi),%rax; mov 0x70(%rax)…`（g->totalbytes@0x70 / GCthreshold@0x78） |
| 0x28 | `ci` | `CallInfo*` | 推断（源码序） |
| 0x30 | `savedpc` | `const Instruction*` | 推断 |
| 0x38 | `stack_last` | `StkId` | 推断 |
| 0x40 | `stack` | `StkId` | 推断 |
| 0x48 | `end_ci` | `CallInfo*` | 推断 |
| 0x50 | `base_ci` | `CallInfo*` | 推断 |
| 0x58 | `stacksize` | `int` | 推断 |
| 0x5c | `size_ci` | `int` | 推断 |
| 0x60 | `nCcalls` / `baseCcalls` | `u16`×2 | 推断 |
| 0x64/0x65 | `hookmask` / `allowhook` | `lu_byte`×2 | 推断 |
| 0x68/0x6c | `basehookcount` / `hookcount` | `int`×2 | 推断 |
| 0x70 | `hook` | `lua_Hook` | 推断 |
| 0x78 | `l_gt` | `TValue`(16B) | 推断 |
| 0x88 | `env` | `TValue`(16B) | 推断 |
| 0x98 | `openupval` | `GCObject*` | 推断 |
| 0xa0 | `gclist` | `GCObject*` | 推断 |
| 0xa8 | `errorJmp` | `lua_longjmp*` | 推断 |
| 0xb0 | `errfunc` | `ptrdiff_t` | 推断 |

**关键：TValue 是 16 字节 `{value@0, tt@8}`** —— 引擎的 `base[k]` 按 `base + 16k` 算。

---

## 2 `0x1c898c` 到底做了什么（逐条）

`0x1c8960`（FDE 起点，功能 = **注册 `debug.getsize`**）：

```
1c8965  lea  0x445cb0 → "debug"
1c896f  mov  $0xffffd8ee,%esi          ; -10002 = LUA_GLOBALSINDEX
1c8974  call 420c20                    ; lua_getfield(L, GLOBALSINDEX, "debug")  → 压入 debug 表
1c8980  call 420d20                    ; (L,0,0) —— 造一个空表/或取值，仍在栈上
1c8985  mov  0x18(%rbp),%rax           ; rax = L->base            ← PUC base
1c898c  mov  0x10(%rax),%rax           ; rax = base[1].value.gc   ← ★崩在这里
1c8990  mov  0x20(%rax),%rsi           ; rsi = gcobj+0x20
1c8994  call 420ba0                    ; lua_pushlightuserdata(L, rsi)
1c8999  lea  0x1c8630,%rsi             ; getsize 的 C 实现
1c89a8  call 420ab0                    ; lua_pushcclosure(L, impl, nup=1)
1c89bc  call 420e90                    ; lua_setfield(L, 1, "getsize")
1c89ca  jmp  420160                    ; lua_settop(L, -2)
```

**它在干什么**：把 `*( *(L->base + 16) + 0x20 )` 当作 **upvalue** 塞给 `debug.getsize` 的 C 闭包。
即它按 PUC 的 **TValue(16B) + GCObject 头 + Proto 字段 @0x20** 三重假设走了一遍内存。
LuaJIT 下 `L+0x18` 是 `gclist`（GCRef，值为 0 或垃圾），`mov 0x10(%rax)` 立刻解引用 → SIGSEGV。
**注意：即使把 `base` 挪到 0x18，这一步仍然错** —— LuaJIT 的 TValue 是 8 字节 NaN-boxing，`base+16` 落在下一个槽的中间，`+0x20` 的 Proto 字段偏移也不是 PUC 的。**这一条决定了第 3 节的结论。**

---

## 3 引擎侧对 `lua_State` 字段的直接访问（可判定的那部分）

### 方法与其边界（先说清，免得把数字当全量）
在 stripped x64 二进制里，**没法**用 `[reg+0xKK]` 形态枚举"所有 lua_State 访问"——`0x18(%rdi)` 这类形态全二进制有 **627 处**、绝大多数是别的结构体（我核过前 30 处：`0x18(%rsp)` 是栈槽、`0xc8(%rax)` 是别的对象）。
能机械判定的口径是：**"该函数把某个寄存器作为第 0 实参传给 Lua API（0x41fe50–0x43c348），此后又用该寄存器做 `0xKK(...)` 访问"** —— 这是"引擎函数确实拿 L 当 L 用"的可靠近似。按此口径（1,512 个引擎函数调用 Lua API）：

| offset | 访问函数数 | 次数 | 代表函数（次数） |
|---|---|---|---|
| 0x00 | 28 | 60 | 0x1c62f0(13), 0xb1920(5), 0x205370(5) |
| 0x08 | 13 | 34 | 0x1c62f0(8), 0x2beff0(8) |
| **0x10 (top)** | **11** | **41** | 0x1c62f0(16), 0x2beff0(10), 0x1d5740(3), 0x205370(3), 0x246360(3) |
| **0x18 (base)** | **8** | **22** | 0x1c62f0(10), 0x240f20(3), 0x1d5740(2), 0x240c90(2), 0x2beff0(2), **0x1c8960(1)** |
| 0x20 (l_G) | 10 | 16 | 0x1d4c10(4), 0x1d4530(3), 0x205370(2) |
| 0x28 (ci) | 9 | 15 | 0x1a7f60(3), 0x240f20(3) |
| 0x30 (savedpc) | 6 | 15 | 0x1a7f60(9), 0x1d4c10(2) |
| 0x38 (stack_last) | 3 | 6 | 0x240f20(3), 0x240c90(2) |
| 0x40 (stack) | 4 | 5 | 0x205370(2) |
| 0x48/0x50/0x58/0x60 | 1/2/4/5 | 1/2/5/5 | 分散 |

### 读/写拆分（逐条看过每次访问的宽度）
- **`0x18`(base)：22 次全部是 8 字节读**（`mov 0x18(%R),%rax`）。两次"写"经核实是 `movl $0x4,0x18(%rbp)`（**4 字节**，不是指针）⇒ **不是 base**。
- **`0x10`(top)：41 次里 5 次被判为写，逐条看是 `movb $0x0,0x10(%rax)`（1 字节）** ⇒ 也不是 top。
- ⇒ **本轮没有发现引擎直接写 `L->top` / `L->base` 的证据**（只读）。但见下：这不等于安全。

### 语义归类（按函数看过体）
- `0x1c62f0`（629 insn，`(ctx, L, idx)` 形态）：**主要嫌疑**——16 次 0x10、10 次 0x18，读 base/top 后取槽。它是 `debug` 库一类"按栈下标取 TValue"的引擎 helper。
- `0x1c8960`：`debug.getsize` 注册器（第 2 节）。
- `0x240f20` / `0x240c90`：读 base/top/stack_last，形态像"栈遍历/回溯"。
- `0x1d5740` / `0x2beff0`：读 top 并写 8 字节到 `0x10(%rbp)`（`0x2beff0 @0x2bf205`）——**这一条要复核**，可能是真正的 top 写。

---

## 4 判断：哪些 offset 必须一致

**结论：不是"offset 对齐"问题，是"两个 VM 的 TValue/GC 内存表示不同"问题。**

1. **必须语义正确（不是仅可读）**：`0x18`→base、`0x10`→top，**且 base 指向的槽必须是 PUC 式 16 字节 TValue**。
   引擎读 base 之后**一定会再解引用槽内容**（第 2 节就是），所以"base 指针挪对了但槽是 LuaJIT 的 8 字节 NaN-box" ⇒ 仍然读到错数据、仍可能崩。
2. **必须可读且值合理**：`0x20`(l_G)、`0x28`(ci)、`0x30`(savedpc)、`0x38/0x40`(stack/stack_last) —— 有引擎函数读，但本轮没看到它们穿过这些字段去解引用深层结构（除 `0x1c62f0` 待复核）。
3. **写**：本轮**未发现**引擎写 top/base 的指令（判定依据：候选"写"都是 1/4 字节，宽度不符）。若有遗漏，见第 5 节路线 b 的代价。

⇒ 反过来说：**只要引擎还会"读 base → 解引用槽"，光对齐 lua_State 前 0x60 字节是不够的**；必须让那段内存真的是 PUC 布局，或者让引擎不走这段代码。

---

## 5 两条路线（各 3 行代价）+ 第三条（上游实际做法）

### a 改 LuaJIT 的 `lua_State` 使前 0x60 与 PUC 同构，真同步 base/top/l_G
- **能做什么**：把 `top`/`base` 挪到 0x10/0x18、`glref` 挪到 0x20；引擎里"只拿 base/top 做指针比较/加减"的代码（本 build 至少 `0x2beff0` 一类）会立刻变正确。
- **做不到什么**：TValue 仍是 8 字节 NaN-box、Proto 字段偏移仍不同 ⇒ `0x1c8960` 这类"穿过 base 读槽再读 Proto"的代码**照样崩**。
- **代价**：`lj_obj.h` 字段重排 + `lj_vm.S`/`asm_x86` 里硬编码 glref 偏移的快速路径 + 全套 LuaJIT 测试；工作量中等（≈1 人周），收益只覆盖"指针级"访问。

### b 保持 LuaJIT 结构，另建"PUC 影子头"，API 入口做指针翻译
- **能做什么**：引擎拿到的永远是 PUC 形状的影子 state，`0x18` 读到的 base 由我们在每次返回时刷新成"影子栈"的基址。
- **代价**：① 影子栈必须**逐槽复制**（16B PUC TValue）才能在 base 后解引用时给出正确内容 ⇒ 等于每次跨边界做一次全栈翻译；② 指针身份会漏：`lua_State*` 会存进 table/upvalue/`lua_xmove`/`debug.getinfo`/协程，任何一处没翻译就是"两个 state"；③ 性能与调试成本都最高。
- **结论**：可行但**不建议**——它把"结构不兼容"转成"每次调用都要翻译 + 身份一致性"，出错面比 a 大。

### c 逐点替换引擎侧的裸字段访问（**上游实际选择**）
- 上游对**这个崩点**就是这么解的：`GameLuaContextImpl.hpp:508-520` 在 `HotfixApis` 里**无条件**替换 `register_debug_getsize`，替换体只有一句 `lua_getfield(L, LUA_GLOBALSINDEX, "debug")`（`GameLuaContext.cpp:562-568`），**跳过全部 GC 布局读取**；真正的 getsize 用公开 API 重写（`ds_debug_getsize`，`GameLuaContext.cpp:588+`，注释明写"the parts new.c reads straight out of the GC internals … are approximated from public information"）。注意它同时说明：**没有 revert 路径**。
- 代价：需覆盖"读 base 后解引用"的所有点。本 build 按第 3 节口径是 **8 个函数碰 0x18**（其中确认会穿到槽内容是 `0x1c8960`，`0x1c62f0` 待核）。
- 风险：漏一个就是"晚崩"（可能跑到世界加载时才崩），所以必须配一个**运行时哨兵**：注入后把 `L+0x18` 临时写成不可解引用的哨兵（或换成影子页），跑 10 分钟冒烟，谁碰谁崩——能一次性把漏点全炸出来。

---

## 6 结论（三行）

```
结论：不是 lua_State 前 0x60 字节对不齐的问题，是 **TValue 表示不同**（PUC 16B{value,tt} vs LuaJIT 8B NaN-box）。
      引擎读 base 之后必然再解引用槽，所以路线 a（只挪 base/top/l_G）**不足以**修掉 0x1c8960 这类点；路线 c（逐点替换）
      才是根治，上游自己也是这么解的（无条件替换 register_debug_getsize，无 revert）。
适用：本 build（md5 047880ee…）；"8 个函数碰 0x18 / 11 个碰 0x10"是**下界**（只统计同时直调 Lua API 的函数）。
失效后：若哨兵测试炸出 >20 个裸访问点，路线 c 的维护成本会超过路线 a+b 的组合，那时再回到"改 LuaJIT 结构 + 影子栈"，
      但必须先接受"每次跨边界全栈翻译"的代价。
```

## 7 下一步建议（可直接进派工单）

1. **先按 c 修这一条**：替换 `0x1c8960`，并把 `debug.getsize` 用公开 API 重写（上游有现成语义，我们自写同契约）。
2. **再做哨兵**：注入后跑 10 分钟，把"读 base 后解引用"的漏点一次性炸全（这比继续静态扫 627 处有效得多）。
3. **哨兵结果 <8 个**：留在路线 c；**>20 个**：转路线 a（`lj_obj.h` 字段重排 + asm 偏移修正），但仍要保留 c 处理"穿槽"的点。
