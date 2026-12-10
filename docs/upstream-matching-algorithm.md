# 上游"新二进制 → 104 条"完整算法（只读源码取证，逐条给 文件:行）

源码根：`~/source/DontStarveLuaJIT2/src/FunctionRelocation`（下称 `FR/`）与 `src/SignatureProvider`。

## 0. 一句话流水线

```
函数枚举            →  两侧特征提取        →  候选投票   →  打分   →  消歧   →  输出
Nucleus+FDE+split     blocks/consts/calls     window hit   W_* 五项   SCORE_T/M + 双通道一致   pattern + pattern_offset
FR/NucleusAdapter.cpp  FR/ModuleSections.cpp   FR/Signature.cpp  FR/MatchPolicy.hpp  FR/MatchPolicy.hpp+Signature.cpp  FR/Signature.cpp
```

调度入口只有一个：`fix_func_address_by_signature`（`FR/Signature.cpp:1484`）。**顺序是固定的四级**（`Signature.cpp:1488-1505`）：

```
1 scan_by_short_body()     ← 小函数（≤256B）专用，最先跑
2 scan_by_micro_windows()  ← 主力：窗口投票 + 特征打分
3 scan_by_unique_const()   ← 唯一字符串 xref（PIC 兜底）
4 return nullptr           ← fail-closed，绝不放宽
（只有 target.function_table 为空时才走 scan_by_block + LCS；Linux 下 LCS 分支 assert(false)，Signature.cpp:1541）
```

---

## 1. 目标侧函数枚举（`NucleusAdapter.cpp`）

```
输入：stripped 目标二进制路径
处理：
  ① load_binary(path)                                 FR/NucleusAdapter.cpp:194
  ② nucleus_disasm(binary, options)                   FR/NucleusAdapter.cpp:202
       options.strategy_function.name = "linear"       FR/NucleusAdapter.cpp:181-183  ← 线性扫描，不是递归下降
  ③ cfg.make_cfg(&bin,&disasm) → cfg.functions(end 独占)  FR/NucleusAdapter.cpp:208
  ④ Linux 且 options.eh_frame：解析 .eh_frame 的 FDE      FR/NucleusAdapter.cpp:250
       enumerate_function_ranges_elf(image, fdes) → refine_function_table(table, authoritative)  :258
  ⑤ split_at_known_entries(export_vas)                 FR/NucleusAdapter.cpp:262     ← 导出入口把父函数劈开
输出：FunctionTable（升序 spans，字段见下）
```

**为什么要 FDE 复核**（原文注，`NucleusAdapter.cpp:251-253`）：
> "CFG discovery can stop at the first `RET` and detach the taken error branch"

即线性 CFG 会把"ret 后面的 err 分支"甩掉；FDE 的 extent 是权威边界，所以 `refine_function_table` 用 FDE 去**替换/裁剪** CFG span。
（`FR/FunctionTableRefinement.hpp`：FDE 覆盖的部分按 FDE 切，FDE 之外的 CFG span 保留。）

`FunctionTable` 结构（`FR/FunctionTable.hpp`）：`std::vector<Function> functions`（按 address 升序）+ `containing(addr)`（二分找 `[address, address+size)` 包含者）。

**我们照抄要准备什么**：一个 `FunctionTable{address,size}` 数组 + `containing()`。
枚举器三件：线性反汇编（capstone/iced 等价物）、`.eh_frame` FDE 解析器、导出入口切分。
**这一步是 build 无关的**，是我们 `dstjit sig` 目前缺的第一块（我们已有的 FDE 全解析正好是这层的原料）。

---

## 2. 两侧特征提取（`ModuleSections.cpp`）

### 2.1 训练侧（`liblua51`，带符号）

```
输入：有符号模块路径
处理：init_module_signature(path)                      FR/ModuleSections.cpp:167
   get_module_sections(path)  → .text/.rdata/.data 等      :169
   enumerate_module_symbols(path) → 遍历**外部可见的 FUNCTION 符号**  :173-179
     → own_symbol_addresses[name] = va
   insert_import_slot_names(...) → 导入槽名字             :185
   known_functions[name] = Function{address,size=0,...}   :192-196
   has_names = true                                       :199
   scan_module_function_features()  :613 → 若有 has_names：**急切**给每个具名函数备特征  :620-640
输出：known_functions（名字↦Function）+ 每函数的 blocks/consts 特征
```

### 2.2 目标侧（stripped，无符号）

```
输入：目标二进制（同一套 Nucleus 枚举结果）
处理：scan_module_function_features()   FR/ModuleSections.cpp:648-660
   has_names == false ⇒ **惰性**：只建 Function 外壳，build 时再按需 ensure_function_features
```
（上游自己也只在需要时才反汇编目标函数，避免对 544 万字节全量扫。）

### 2.3 特征是什么（`FR/ModuleSections.hpp:28-58` + `ensure_function_features` `ModuleSections.cpp:513`）

```c
struct CodeBlock {                       // 特征的最小单位
  uint64_t address, size; size_t insn_count;
  std::vector<std::string> consts;             // 引用到的字符串（走 LEA/mov 的 rodata）
  std::vector<uint64_t> call_functions;        // 函数内 call 目标
  std::vector<uint64_t> external_call_functions;
  std::vector<int64_t>  const_numbers;         // 立即数
  std::vector<int64_t>  const_offset_numbers;  // 结构体偏移类立即数
  size_t remote_rip_memory_count;
  Function *function;
};
struct Function { uint64_t address; size_t size, insn_count; bool features_ready; ... };
```
提取方式：`ensure_function_features` 只反汇编**前 min(size,256) 字节**（`ModuleSections.cpp:513`），
用 `ScanCtx::scan_function` 产出 blocks，再 `finish_function_feature_hashes` 算 `consts_hash` 等。

**我们照抄要准备什么**：一个 `FunctionFeatures` 中间结构（strings / imms / call_edges / size），
两侧同构、可哈希；训练侧来自符号表切分，目标侧来自 FDE 切分。这是**唯一需要两份对齐的数据结构**。

---

## 3. 匹配本体：投票 + 打分（`Signature.cpp:1174` / `MatchPolicy.hpp`）

### 3.1 窗口生成（`FR/MicroWindow.hpp`）

```
切分：遇到 CALL、以及"非落地的 JMP"处切断；切断用的那条指令本身**丢弃**   MicroWindow.hpp:11 / :50
弃段：指令数 < 5 的段直接跳过                                              MicroWindow.hpp:107
窗口：段内 5..16 条指令，步长 1                                          MicroWindow.hpp:109
弃窗：非通配字节 < 5 的窗直接跳过                                          MicroWindow.hpp:119
排序：按权重降序（常量/调用/立即数越多越靠前）
```
⚠ **一条硬结论**：`lua_gettop`（2 条指令）、`lua_pushnil`、`lua_pushboolean` 这类函数**根本不产生任何窗口**
（段内指令 < 5 即跳过）。所以 B 档方法对它们天然无效——这解释了上一份线索表里 C2 的存在。

### 3.2 投票（`Signature.cpp:1205-1235`）

```
对每个窗口 w：
  ① 在**训练模块 .text** 内扫 w.pattern：命中必须**全部落在 original 函数体内部**，否则弃该窗
  ② 在**目标 .text** 从 limit_address（=锚基址）开始扫：
     每个命中 m → e = function_table.containing(m)；e<limit_address 或已被 known_functions 占用的跳过
  ③ vote = (raw_match, entry)，同一窗口对同一 entry 只算一次 ⇒ "distinct window hits"
```

### 3.3 打分（`FR/MatchPolicy.hpp:31-149`，全部常量原文）

```
SCORE_T = 3.0f           绝对阈值，候选总分必须 ≥ 3.0（MatchPolicy.hpp:33）
SCORE_M = 1.5f           唯一性裕度：best - second ≥ 1.5（:38）

W_VOTE_PER_WINDOW = 1.0f     每"不同窗口命中" +1.0，**封顶 8.0**（:46-47）
W_CONST = 10.0f              × |train_strings ∩ target_strings| / max(1,|train|)（:51,:114-125）
W_IMM   = 4.0f               × |train_imms ∩ target_imms| / max(1,|train|)（:54,:129-139）
W_SIZE  = 2.0f               target_size ∈ [0.5×train_size, 3.0×train_size] 时给（:57-59,:143-149）
W_CALL_STILL = 1.0f / W_CALL_INLINED = 0.8f / W_CALL_MISSING = -0.5f（:62-64）
W_CALL_INLINED_COVERAGE = 0.5f（:68）

稳定立即数门：|imm| < 0x10000 或命中 12 个已知值（TValue 类型码一类）（:75-85）
```
特征侧还要做 `flatten1`：把"直接调用的 helper 的函数体特征"并入候选特征（`flatten1_features(train_own, helper_edges)`，`Signature.cpp:1247-1249`）——
**这就是为什么薄封装函数也能被区分**：它自己没串，但 helper 的串被拉进来参与 jaccard。

### 3.4 消歧与接受（`FR/MicroWindow.hpp:245` build_feature_candidates → `FR/MatchPolicy.hpp:302` accept_candidates）

```
build_feature_candidates()：按 entry 聚合 → 每 entry 算 (vote, const, imm, size, call) 五项分   MicroWindow.hpp:245-298
accept_candidates()：
  ① **双通道**：compact 与 flatten1 两套特征各算一次 argmax           MatchPolicy.hpp:307-320
  ② 两个通道都 >0 且指向不同 entry ⇒ 直接拒绝（disagree）
  ③ best 总分 < SCORE_T ⇒ 拒绝
  ④ 存在第二候选时 best-second < SCORE_M ⇒ 拒绝
  ⑤ 唯一通过者 → 返回 {entry, chosen_raw_match}
失败一律 fail-closed（`Signature.cpp:1266-1284` 打 warn 后 return nullptr）
```
最后 `scan_by_micro_windows` 还会在"命中该 entry 的窗口"里选**最长 pattern**作为最终签名，并算出 target 侧
`pattern_offset = entry - raw_match`（`Signature.cpp:1290-1320`）。

**我们照抄要准备什么**：五项常量 + 双通道接受器 + `flatten1`（helper 边表）。
helper 边表来自"训练侧被 ≥N 个 API 调用的内部函数"——正是我们线索表里的 pivot/index2adr 那层。

---

## 4. 那 31 条"纯访问器"上游到底怎么认的（关键答案）

**不是靠窗口，是靠 `scan_by_short_body`，而且它在调度顺序里排第一**（`Signature.cpp:1494`）。

源码注释就是证据（`Signature.cpp:810-813`，原文）：
> `// Short / distinctive bodies: whole-body hex pattern (same wildcards as`
> `// create_signature). Accept only when train hits stay inside original and`
> `// target hits collapse to a single Nucleus entry. Covers tiny exports`
> `// (e.g. lua_pushnil 17B) where micro-windows lack SCORE_T signal.`

算法（`Signature.cpp:814-985`）：

```
leaf = (fn.size <= 256 ? fn.size : function_leaf_size(fn,128))   :821 / :806-808
候选模式（按序试）：
  0) **整个 leaf 的原始字节**（不加通配）                       :846-855
  1) create_signature(leaf) 与 {32,24,16,12} 的截短版（带重定位通配）  :857-873
  2) 原始固定前缀：截到第一个 E8/E9 之前的字节，长度 ≥8 才用        :874-881
验证（训练侧）：模式在训练 .text 的**全部命中**都必须落在 original 内     :900-912
验证（目标侧）：
  entry_earliest[entry] = 最早命中
  只有 1 个 entry ⇒ 直接取                                   :943-947
  多个 entry ⇒ 取"**leaf 尺寸最接近训练侧**"的那个：
              唯一最优（ties==1）且尺寸差 ≤ 32 才算             :948-970
  再来一道比例门：目标 leaf / 训练 leaf ∈ [0.4, 2.5]           :972-981
输出：pattern_offset = entry - match                          :983
```

⇒ **答案**：`lua_gettop`（2 条指令、~10 字节）是"整段原始字节精确匹配"出来的；
多个候选时用**尺寸最接近 + 差值 ≤32 + 比例 0.4~2.5** 消歧。既不用字符串，也不用调用图，更不用地址顺序。
（地址顺序完全没用到：`scan` 在整段 `.text` 里搜模式，靠唯一性命中。）

---

## 5. 失败与自愈

```
失败：audit_miss 只是**记录**（ResolveReport.status/detail），不改变策略；
      fix_func_address_by_signature 四级全败 ⇒ return nullptr ⇒ 上层按 fail-safe 处理
      （plugin_core_vm 侧解析失败 ⇒ 不装钩，按 game 跑；见 VmSwitch.cpp）
自愈：ProviderDesc.repair 钩子存在，repair_entry() 会调它（SignatureProvider/SignatureScan.cpp:582-596）
      但**当前所有 provider 都是 .repair = nullptr**：
        ProfilerSignatures.cpp:117, FpsSignatures.cpp:108, NetworkRpcSignatures.cpp:99,
        NetworkSimSignatures.cpp:68, NetStatsSignatures.cpp:91, NetworkTickSignatures.cpp:70,
        ShadowSignatures.cpp:199, VbpoolSignatures.cpp:75
      没有 repair 时：out.status = DecodeFailed, detail = "provider has no repair algorithm for this entry"
      其余自愈手段只有 **缓存校验**：cache_identity_matches() 比 module_digest + game_version
      （SignatureScan.cpp:600+）；版本变了缓存直接失效，重跑签名而不是修补。
```
⇒ **结论：上游没有"自愈"，只有"缓存失效重算 + 解析失败就不装"**。这一点我们必须照抄其口径，别自己发明 repair。

---

## 6. 复刻清单（最小可行组件，各含 输入/输出/验收）

| # | 组件 | 输入 | 输出 | 验收（可机械判定） |
|---|---|---|---|---|
| 1 | `enumerate_functions` | 目标 ELF | `FunctionTable{address,size}` 升序 + `containing()` | 与 `.eh_frame` FDE 条数/边界一致；覆盖 .text ≥95% |
| 2 | `elf_fde` | `.eh_frame` | `[(start,end)]` | 条数、并集覆盖率、无重叠 |
| 3 | `features` | FunctionTable + .text/.rodata | 每函数 `{strings, imms, calls, size}` | 对训练/目标同构；抽样人工核 5 个函数的串表 |
| 4 | `training_names` | 有符号 lua51 | `name → va` | 与 `nm -D` 比对一致 |
| 5 | `short_body_match` | 训练+目标函数表 | `(entry, pattern, pattern_offset)` | 对 ≤256B 函数命中率；多候选时 ties==1 且 diff≤32 |
| 6 | `micro_windows` | 训练函数指令流 | `[{pattern, train_offset, weight}]` | 窗口数 >0；每窗非通配字节 ≥5 |
| 7 | `vote+score` | 目标函数表 + 两侧特征 | `candidates[entry] → 五项分` | 常量与上游一致（3.0/1.5/1.0/8/10/4/2/±0.5） |
| 8 | `accept` | candidates | `{entry, raw_match}` 或 nullptr | 双通道一致 + SCORE_T + SCORE_M |
| 9 | `signature_out` | 接受结果 | `pattern + pattern_offset + module_digest` | 同 build 重跑结果**逐字节相同**；换 build 仅锚变 |

**建议顺序**：1+2 → 4 → 5 →（此时 31 条 C2 已经能认）→ 3+6+7+8 → 9。
先把"能认"做出来，再谈"能自动认全"。

---

## 7. 三行结论

```
结论：上游根本不用"字符串线索表"；它是"训练模块 vs 目标模块的函数级对拍"——小函数走整段字节精确匹配
      （scan_by_short_body），大函数走 5..16 指令微窗投票 + 五项特征打分（SCORE_T=3.0/SCORE_M=1.5 双通道一致）。
      我们需要照抄的是**函数枚举(FDE) + 两侧特征 + 两段式匹配**这三件，而不是它的签名 JSON。
适用：任何"同源 PUC 5.1、静态链入、stripped"的二进制；换 build 只影响锚，匹配规则不变。
失效后：强 LTO/内联会让"尺寸最接近+差值≤32"失效（函数被合并/拆分）⇒ 先跑 FDE 复核看 span 是否被合并，
      再退化到微窗投票；两者都失败就 fail-closed 不装钩（上游也是这个口径：宁可 PUC 跑，不猜地址）。
```

## 8. 与我们现有 `dstjit sig` 的差距（一句一条）

```
有：FDE 全解析（12203 条）、双锚、唯一 pattern、check 复核、build_id 报告
缺 1：函数枚举（把 FDE/CFG 变成 FunctionTable 并 containing()）——第 1 步，没有它后面全无从下手
缺 2：训练侧（我们没有一份带符号 PUC 5.1 来对拍；上游自带 liblua51 + 符号）
缺 3：特征与打分（我们目前只有"唯一 pattern"，没有投票、没有 SCORE_T/SCORE_M、没有 flatten1）
缺 4：小函数通道（我们只有"唯一命中即接受"，遇到 2 指令的 gettop 会 0 候选）
```
