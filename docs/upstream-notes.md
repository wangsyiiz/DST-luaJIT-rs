# 上游做法笔记（#6–#10，逐面四问）

只读取证，源：`~/source/DontStarveLuaJIT2`（下称 `UP/`）。每条带 `文件:行`；读不到的写【未验】/【未找到】。
我们的条件固定在：**Linux 专服、单 .so 注入、无插件系统、目标 stripped、master+caves 两进程**。

---

# #6 崩溃护栏 + 配置级联 + 日志

## ① 完整链路

```
崩溃护栏（仅 Windows 客户端）
  DontStarveInjector.cpp:238 check_crash()
    └ 三道前置门：getenv("SteamClientLaunch") / InjectorCtx.IsClient / #ifndef NDEBUG  ⇒ 任一不满足直接 true
    └ UP/src/DontStarveInjector/util/Unsafedata.hpp:66 allow_inject(sentinel_path())
         sentinel_path = <客户端存档目录>/unsafedata/luajit_crash.json        Unsafedata.hpp:23-26
         kArmed   = "{1}"  （注入前写）                                      Unsafedata.hpp:37-39
         kSkipped = "{2}"  （上一轮 armed 却没能走到 post-init 时写）          Unsafedata.hpp:40-42
         allow_inject：读到 armed ⇒ 写 skipped 并返回 false（**只跳一次启动**）
                        否则写 armed 返回 true                               :66-79
  调用点：DontStarveInjector.cpp:353 + sdk::steam::Initialize 之后（要 SteamID 才能算存档目录）  :248-250
  「清」的时机在 **mod 侧**（Lua）：走到 post-init 写成功标记 —— 见 CHANGELOG 与 Mod/scripts（本仓未逐行取证标【未验】）

配置级联（ds::config）
  ConfigSource 优先级 = 位序：ModinfoDefault < LuajitConfig < SaveFile < EnvOrCmd   ConfigSource.hpp:4-16
  生产入口 resolve() 固定层序：                                                      ConfigResolve.cpp:9-27
      modinfo 默认 → luajit_config.json → **客户端 SaveFile / 服务端 ModOverridesSource** → env|cmdline
  ensure_resolved()：懒跑一次并缓存                                          ConfigSession.hpp:10-11
  refresh_cascade_after_plugins()：插件 ds_plugin_module_init 注册完业务键后再解一次
      原因：业务键（AngleBackend/VBPool/NetworkOpt/…）归各插件的 module_init，L0 不种         ConfigSchema.hpp:42-44
      VM 三键必须**在 L0 就种**：DynamicPluginLoader 可能整模块跳过（load_failed/abi_mismatch/
      missing_init/init_failed/duplicate_stem），apply_partial 会丢掉未知键 ⇒ LuaVmType 丢失 ⇒
      get_lua_vm_type() 返回 unknown ⇒ 降级 game VM ⇒ 多一次纯原版启动                           ConfigSchema.hpp:60-70
      重复注册由 add() 比对；refresh 后**记录分歧**而不是静默                            ConfigSchema.hpp:69

日志
  DontStarveInjector.cpp:289-338
  · 文件名按进程与角色分开：client / **server_master / server_caves**                :298-301
  · Windows 用 basic_file_sink_st(path, false) = **追加**，注释原文：
    "Append, do not truncate: the failure a user is reporting survived the process exit,
     and the next launch used to erase it before anyone could read it."              :294-296
     Linux 用 basic_file_sink_st(path) = **默认截断**（这里是有意/无意的平台差异）        :300
  · 默认级别 err；DEBUG 构建 trace；挂调试器时 debug；flush_on(trace)                 :305-311
  · log_level（env/启动参数）显式覆盖；from_str 未知→off，所以**未知值被判非法并保留默认 + 打 error**  :314-329
  · set_level 作用于所有已注册 logger（签名模块的日志跟着变）                          :313-314
```

## ② 我们的条件下用不了的段
- `check_crash()` 在 Linux 专服上**恒 true**（三道门里 `SteamClientLaunch`/`IsClient` 都不成立）⇒ 崩溃护栏对我们**等于不存在**，必须自建（服务端没有客户端存档目录，`unsafedata::dir()` 在专服返回空 → `allow_inject` 直接 true）。
- 配置级联的 `SaveFileSource` 是客户端存档路径解析；服务端走 `ModOverridesSource`。我们无插件系统 ⇒ **不需要 `refresh_cascade_after_plugins` 这一步**，但只要保留"业务键由后加载方注册"的模式，就必须保留"种子 + 重解 + 记录分歧"。
- 日志 `client` 分支与 msvc_sink 无关。

## ③ 看似多余其实是加固的动作
1. **护栏只跳一次**（`allow_inject` 用 armed/skipped 两态）：陈旧的崩溃记录永远不会永久禁用注入器。漏了会怎样：一次崩溃把注入器永久关掉，用户以为"装了没效果"。
2. **写 armed 在注入前、清在 post-init 后**：窗口正好包住"接管 VM → 游戏跑起来"这一段，任何早退/崩溃都留痕。
3. **配置键在 L0 先种**：漏了就是"多跑一次 55 秒纯原版启动"（ConfigSchema.hpp:60-70 原文推演）。
4. **日志追加（Windows）**：漏了就出现"崩溃日志被下一次启动清掉"。
5. **log_level 未知值 = 保留默认 + 报错**：漏了的话一个拼写错误把全量日志静默关掉。

## ④ 照抄要点
- 数据结构：`sentinel{state: armed|skipped}` 单文件；`ResolvedConfig` + `source_of[key]` 记录每个键的胜出来源。
- 中间文件：`luajit_crash.json`（我们的服务端放在 **exe 同目录或 data/ 下**，因为专服没有存档目录）；`luajit_config.json`。
- 必须保持的不变量：
  1. 护栏是"跳一次，不是禁用"；
  2. armed 必须在"接管前"落盘，清必须在"post-init 成功"后；
  3. 层序固定 modinfo < config file < (save|overrides) < env/cmd，且每键记录来源；
  4. 未知 log_level 保留默认 + 报错；
  5. master/caves 日志必须分文件（同一台机两进程）。

---

# #7 ReplaceApis（逐 API 装钩 / anchor / 回滚）

## ① 完整链路

```
ReplaceLuaModule.cpp:14-34（入口）
  · 用签名把每个导出名折算成地址：lua_module_base() + signature.offset
  · NoteGameLuaExport / NoteGameLuaExportsForDebugSymbols（给调试符号表）
  · CacheRuntimeSetup(mainPath, signatures, exports)
  · luaType = get_lua_vm_type(ensure_resolved())，RequestVmType + ReinitializeCurrentVm

GameLuaContextImpl.hpp:367 ReplaceApis
  ① 过滤待钩名单：UseGameIO() && luaopen_io ⇒ 跳过              :371-373
                   GetLuaExport(name)==nullptr ⇒ 跳过并 warn    :375-379
  ② 目标地址 = lua_module_base() + offset                       :387-388
     Windows-only 两处入口修正：lua_getstack 探 `0f b6 ?? ?? c3`（target[0..4]）则 +0x20；lua_getinfo 探 `80 3a 3e`  :390-406
     （注释：签名目标是引擎自己的入口；运行时那里的 jmp 必是上一次 Gum 替换）                :410-412
  ③ replacer = GetLuaExport(name)（我们自己的实现）             :413
     replacer == target ⇒ 跳过（否则自跳死循环）                 :416-421
  ④ FastHook::Install(interceptor, target, replacer, isAnchor ? &trampoline : nullptr)  :420
     ALREADY_REPLACED && isVmAnchor：
        已有 native trampoline 缓存 ⇒ **保留旧钩**（它按 currentCtx 分发，跨 VM 通用）     :421-430
        没缓存 ⇒ error + break（硬失败）                                              :422-425
     ALREADY_REPLACED && 非 anchor：
        先 FastHook::Revert 再重装（不能叠在已补丁的序言上）                            :432-443
     安装失败（非 OK）⇒ break                                     :444-447
  ⑤ anchor（只认 "lua_newstate"）：记 anchorTargets，并把 trampoline 存进 set_native_new_state()  :448-455
  ⑥ 全成功才把 hookeds 记入 replacedTargets；否则把已装的全部 Revert（anchor 除外），
     失败的回滚项留在 replacedTargets（=撤不干净），打 "reset all hook"，return false        :456-475

GameLuaContextImpl.hpp:476 ResetApis
  · 只撤 replacedTargets 里记的；anchorTargets 一律**保留**（"state creation must stay behind us"）  :481-489
  · 撤失败的留在 replacedTargets（pending）                                    :490-499
  · cfuncHooks.clear()：state 销毁时钩槽必须一起清（下一次 state 的 main.lua 会重新挂）  :500-506

VmSwitch.cpp:298-313 ApplyPendingVmType（回滚判据的唯一使用点）
  · 切换前 previousCtx->ResetApis(...)；若 replacedTargets 非空 ⇒
      error "Defer Lua VM switch: previous API entries were not fully restored" 并**放弃切换**
```

## ② 我们的条件下用不了的段
- **Windows-only 入口修正**（lua_getstack +0x20、lua_getinfo 断言）——Linux 不需要，但**同一类风险存在**：签名 offset 指到"已被别人补丁过的序言"时必须先 Revert。
- `GetLuaExport` 是"从已加载 Lua 模块里查导出"；我们是**单 .so + 静态链入 + 无导出**，replacer 直接来自我们自己的函数指针表（不需要查导出），这一段整体替换。
- 插件系统带来的"跨 VM 复用同一 anchor 钩"（ALREADY_REPLACED + anchor 保留）我们只需要"启动二选一"，但**anchor 只装一次**这条必须留。

## ③ 加固动作（漏了会怎样）
1. **anchor 在 ResetApis 里永不撤**：撤了则 VM 切换后再也拦不到 state 创建 → 新 state 走原生 VM，mod 全部错位。
2. **失败即全量回滚**（包括 anchor 之外的全体）：半装状态是"一部分 API 走 LuaJIT、一部分走 PUC"——这类混跑比崩溃更难查。
3. **ALREADY_REPLACED 非 anchor 必须先 Revert**：直接再装会叠在 Gum 已改写的序言上，trampoline 指向错误位置。
4. **replacer==target 跳过**：自跳死循环。
5. **撤不干净就拒绝切换**（replacedTargets 非空 → defer）：这是唯一防止"两个 VM 同时活着"的闸门。

## ④ 照抄要点
- 数据结构：`replacedTargets`（可回滚清单）、`anchorTargets`（不可回滚）、`native_new_state`（trampoline 缓存）、`cfuncHooks`（按 state 的槽）。
- 必须保持的不变量：
  1. anchor 只装一次、跨"二选一"保留、trampoline 必须缓存；
  2. 任一装钩失败 ⇒ 撤掉本次全部（anchor 除外），返回 false；
  3. 回滚后 `replacedTargets` 必须为空，否则不允许下一次初始化；
  4. 槽里回写 trampoline 是为了"调原生"，它不是可选优化而是正确性前提（否则替换体无法调用原实现）；
  5. state 关闭时必须清钩槽（`drop_state`/`clear`），否则下一个 state 的闭包地址复用会命中陈旧槽。

---

# #8 LuaJIT 产物与补丁（我们要自建的重点）

> 取证方式：luajit 子模块未 checkout（`UP/luajit/` 空）⇒ **改动文件路径与行号【未验】**；
> 依据是 ① `luajit` 分支（fesily/luajit, branch `dontstarve`）的提交历史 ② `UP/CHANGELOG.md` 的逐条变更说明 ③ 我们拉到的头文件 `luajit/src/lua_ds_pucdump.h`（2,174 B，已读全文）。

## ① 补丁清单（按"改了什么 → 为了什么行为"）

```
P1  PUC 5.1 string.dump 桥（核心）
    VM 侧：每次文本编译保存源码（GCproto.dssource / dsnodecount）；string.dump 不再回 Lua，
           改走 C：读 registry2 里的 lj_ds_puc_dump 槽 → 宿主服务 → 真 PUC 5.1 字节码
           CHANGELOG.md:89/91/21 + 提交 0481e3a2 "feat(dump): keep every compile's source and answer string.dump with PUC 5.1"
    ABI：luajit/src/lua_ds_pucdump.h —— 纯 POD，禁止 lua_State/Proto 跨边界（已读全文，见该头注释）
    Lua 面：jit.puc_dump_clear()（30s 后自动调一次，清 dssource），CHANGELOG.md:89
    失败口径：桥缺失 ⇒ 报 "[luajit] Mod '<name>': PUC 5.1 string.dump failed: bridge unavailable"，
            **绝不静默回退 LuaJIT 字节码**（CHANGELOG.md:73，修的就是这个静默回退）
    服务实现：UP/src/DontStarveInjector/core/LuaPucDumpService.hpp —— 每次调用自带私有 PUC 5.1 state，
            只编译不执行；request 用 node_index/node_count/firstline/numparams/nups/is_vararg/child_count
            做原型身份校验（luajit/src/lua_ds_pucdump.h 字段逐条）

P2  第二私有 registry（registry2）
    global_State.registry2tv，与公开 registry 在 cpluaopen 同点初始化，走 index2adr 的
    LUA_REGISTRYINDEX2 伪索引；jit._private_registry() 删除，Lua 侧拿不到
    CHANGELOG.md:46 + 提交 6ef61547 "feat(registry): add an optional second private registry"
    native 侧配套：UP/.../game/PrivateLuaRegistry.{hpp,cpp}

P3  拒绝预编译 chunk（编译期闸门 + 每 state 逃生门）
    LJ_DS_REJECT_BINARY_CHUNKS；lua_ds_allow_lj_bytecode(L, allow) 走 global_State.dsallowljbc
    CHANGELOG.md:81 + 提交 c8860761

P4  5.1 兼容的 lexer / 文案
    - 拒绝文案的 chunk 名按 PUC 5.1 规则填（@/=/binary string/?）           CHANGELOG.md:67
    - 5.1 转义词法单独开关、保持 LuaJIT 自带文案                           提交 7a71e073 / c0528296
    - loadstring 表改写不落在字符串与注释里                                 提交 3ab2b958

P5  引擎相关的三个小补丁
    - 引擎加载 chunk 名字标记（f6db8046 "feat(ds): add engine-loaded chunkname marker"）
    - lua_getinfo_game 处理 NULL source（9dd5e0d9）
    - 去掉 newproxy 补丁、5.1 模式下隐藏 C 闭包 upvalue（22987467）

P6  构建/GC/内存变体（产品化需要）
    - arena GC 变体 + GCMARK/SHADOW_STACK 变体构建（CHANGELOG.md:63）
    - SFIXED root 不被对齐误判为 huge（bb2ab991）
    - mimalloc（提交 a102fb9 "Mimalloc (#58)"）
    - LUA_DATA_API 符号可见性：宿主改写的 data 符号不进 ELF 可抢占域（1a2fac37 等 4 个提交）
```

## ② 我们的条件下用不了的段
- **P6 全套**：arena GC / gengc 变体、mimalloc、SHADOW_STACK 都是"产品化+性能"选项；我们不换 GC 也能跑，先不做。
- **P5 的引擎专用补丁**：依赖 DST 引擎的 `lua_getinfo_game`、chunkname 标记——只有在**我们也要伪装成官方 VM**时才需要；第一版可跳过（代价：debug 信息/报错文案与官方有差异）。
- **P2 registry2**：只在"向 mod 隐藏注入器私有状态"时才需要。我们不做 mod 隔离 ⇒ 可省，但**若将来要发 `jit` 扩展而不暴露内部表，就必须补**。
- **P4 的 loadstring 表改写**：是给"隐藏 jit 表"服务的；我们没有隐藏需求 ⇒ 可省。

## ③ mod 真正依赖的（必须我们自己做）
1. **P1 PUC dump 桥** —— 硬依赖。任何 `string.dump` 取 5.1 字节码的 mod（预编译、热重载、缓存）在没有桥时**要么拿到 LJ 字节码（指纹）要么报错**。官方把"静默回退"当 bug 修（CHANGELOG.md:73），我们照抄这个口径。
2. **P3 拒绝预编译 chunk** —— 兼容性依赖：官方 PUC 5.1 会拒绝 `\x1bLua` 字节码；LuaJIT 默认接受 `\x1bLJ`。不拦则 mod 加载行为与官方不一致，且成为"这服用了 LJ"的指纹。
3. **P1 的 30s 源码清理**（`jit.puc_dump_clear`）—— 内存依赖：不清理则每个 chunk 的源码永久驻留（专服长跑会涨）。

## ④ 照抄要点（最小补丁集）
- 最小集合 = **P1（含 ABI 头 + 私有 PUC state 服务 + 失败文案）+ P3**。
- 中间文件/接口：`lua_ds_pucdump.h`（POD ABI，唯一跨边界物）；`lj_ds_puc_dump` 槽在 registry2 或全局（我们没 registry2 时可先放公开 registry 的固定 lightuserdata key，但**必须不可被 mod 枚举**——这是我们自己的取舍点）。
- 不变量：
  1. 桥缺失/编译失败 **必须报错，不得返回 LuaJIT 字节码**；
  2. 一次 dump 必须做原型身份校验（node_index/node_count/firstline/params/nups/vararg/child_count 全中才转）；
  3. 宿主服务不得在 VM 内分配/释放，所有权只经 owner/release 转移；
  4. 源码缓存必须在世界加载后有限时间清一次（我们照抄 30s）；
  5. 所有 `\x1b` 预编译 chunk 一律按 PUC 文案拒绝（含 `\x1bLJ`）。

---

# #9 VM 选择与 state 创建分流

## ① 完整链路
```
   配置 → 类型：get_lua_vm_type(ResolvedConfig)（ReplaceLuaModule.cpp:29-32）
   请求：VmSwitch.cpp:171 RequestVmType(type, moduleName, reason)
        · 与当前同类型 ⇒ 取消 pending / 忽略                        :172-186
        · liveState != nullptr（已有 state 活着）⇒ 只登记 pending，不立即切   :188-198
        · 否则 ApplyVmType（只换 ctx 与库名，不动已装钩）              :199-200
   应用 pending：VmSwitch.cpp:260 PrepareForLuaStateCreate → ApplyPendingVmType(:293)
        · 先 previousCtx->ResetApis(...)，**撤不干净就放弃切换**         :301-305
        · 再 ApplyVmType + ReinitializeCurrentVm                          :293-295
   重建：VmSwitch.cpp:201 ReinitializeCurrentVm(reason)
        ① LoadLuaModule()（纯 VM 库）
             失败且非 game ⇒ **降级 game（spec M8）**，并再 Load 一次         :210-224
        ② LoadAllInterfaces()（把库导出填进 api 表，name2apis 反向索引）      :228 / GameLuaContextImpl.hpp:293-302
        ③ LoadMyLuaApi()（overrideapis：lua_gc/lua_close 等我们的替换体）      :229 / :320-367
        ④ ReplaceApis(signatures, exports)  失败 ⇒ error + return false     :230-235
        ⑤ HotfixApis(mainPath)                                              :235 / :508-...
   state 创建：VmSwitch.cpp:241 CreateLuaStateForCurrentVm(f, ud, entryName)
        · PrepareForLuaStateCreate(entryName)（空状态时才应用 pending）     :242 / :260-264
        · jit / jit_gen ⇒ api._luaL_newstate()                              :247-249
        · 其它（含 game）⇒ api._lua_newstate(f, ud)（入口仍在我们钩上，api 里是 trampoline）  :251-253
        · MarkLuaStateCreated(L)（记录 liveState + ctx->luaState）            :255 / :266-276
```

## ② 我们的条件下用不了的段
- **pending 切换与 liveState 生命周期**：我们不做热切换 ⇒ 只要"启动时一次 ApplyVmType + 一次 Reinitialize"；`RequestVmType` 的 defer 分支可以整段不要。
- **jit_gen / arena GC 变体**：不做。
- **`_luaL_newstate()` 路径**：这是 LuaJIT 库自带 `luaL_newstate`；我们的 LuaJIT 产物**是否导出 `luaL_newstate` 必须实测**（上游 104 条签名里就没有 `luaL_newstate`，见我们线索表——说明其发行形态未必导出）。没有就得自己用 `lua_newstate` + `luaL_openlibs` 组一个。

## ③ 加固动作
1. **纯 VM 库缺失时降级 game 而不是退出**（M8）：专服无人值守，起不来比"慢一点"代价大得多。
2. **`api._name` 与"真实导出槽"分离**：state 创建永远走 `api`（trampoline），入口永远留给我们 ⇒ 换 VM 不需要重装 anchor。
3. **两处 state 创建分支都经过同一个 Mark**：否则 `liveState` 跟踪漏掉一个，切换判据失效。
4. **`LoadMyLuaApi` 先于 `ReplaceApis`**：替换体表必须先建好，装钩时才能取到 replacer。

## ④ 照抄要点
- 数据结构：`GameLuaContext{ api 表, name2apis, overrideapis, luaType, luaState, LuaModule }` + `VmSwitchCoordinator{ pendingType, liveState, hasRuntimeSetup, signatures, exports }`。
- 启动二选一的不变量：
  1. 初始化顺序固定：Load → LoadAllInterfaces → LoadMyLuaApi → ReplaceApis → HotfixApis，任一步失败即整体判失败；
  2. 纯 VM 库缺失 ⇒ 降级 game，不退出；
  3. `lua_newstate` 入口永远是我们的钩，`api._lua_newstate` 永远是 trampoline；
  4. state 创建/关闭必须成对 Mark（liveState 与 ctx->luaState 同步）；
  5. 二选一必须在**任何 state 创建之前**完成（我们的启动点只有一个：chdir 之后的 entry）。

---

# #10 兼容层四项

## ① puc51_dump（string.dump 桥的服务端）
```
触发点：mod 调用 string.dump(f) → VM 侧 lib_string.c 转换分支（需 LJ_DS_PUC51_DUMP 且 firstline != ~0）
        → 读 registry2 的 lj_ds_puc_dump 槽 → 宿主服务
服务：UP/src/DontStarveInjector/core/LuaPucDumpService.hpp（26 行，纯声明 + 契约注释）
     · 每次调用**自建私有 PUC 5.1 state**，只编译不执行
     · request/result 见 luajit/src/lua_ds_pucdump.h（POD；owner/release 转移所有权；error[256] 必须 NUL 结尾）
失败表现：**硬失败**——报 "[luajit] Mod '<name>': PUC 5.1 string.dump failed: bridge unavailable"
          （CHANGELOG.md:73 明确：修掉"桥缺失就静默给 LuaJIT 字节码"这条可观测指纹）
桥的注册：core.vm 填 VM 的 lj_ds_puc_dump 数据槽；服务经插件服务注册表名 "ds_lua_puc51_dump"
         （LuaPucDumpService.hpp 注释；我们无插件系统 ⇒ 直接函数指针注入）
```

## ② reader EOF 两次
```
【未找到】。在上游源码里没有"reader 必须被调两次"的实现或注释。
  实测到的只有 dump 用的 drain 包装：GameLuaContextGame.cpp:218-227 LuaModDumpReader
    —— 调一次真实 reader，返回空/0 时 FinishChunkDump；不重试、不补调。
  我们此前的"EOF 要调两次"是**我们自己的推断**（PUC 5.1 语义），不是上游事实。
⇒ 结论：这条不写进派工单的"上游要求"里；要验证只能靠真机行为（mod 里 count reader 调用次数）。
```

## ③ authz（授权视图 / 默认 scrub）
```
入口：Mod/scripts/luajit_surface.lua
  · 唯一授权判据 = declares_compat(env)：modinfo.luajit_compatible == true 或 table    :478-502
    注释原文："A mod name substring, the caller stack or EnabledJIT/HideGlobalJIT never grants access."  :477-478
  · 注册时唯一分叉点 = register_env(modname, env)：                                     :507-535
      has_luajit == false（PUC VM）⇒ 直接 return true（无表面可发、也无须清）
      modname == installing_modname ⇒ grant(env, true)（含私有 registry + 两个 injector 表）
      declares_compat ⇒ grant(env, false)
      否则 ⇒ scrub_env(env)
  · scrub_env：给普通 mod 的是白名单库的**私有副本**，删掉 LuaJIT 专有条目
    （jit、debug.upvalueid/upvaluejoin、table.new/clear、string.buffer、package 扩展项、loadlib）  :320-345 / 文件头 2-20
  · 隐藏另一半：GLOBAL.jit 等共享表面在第一个 mod 跑之前就被清；GLOBAL 保留自己的 package、
    保留 DST 的 bit（引擎要用）                                                       文件头 2-17
  · 我们的面：grant_plugin_view() 每 state 一份（写入落到真实 GLOBAL）                :286 / CHANGELOG.md:29
失败表现：无授权 ⇒ 普通 mod 拿不到 jit/ffi，`require("jit")` 报 stock "module not found"；
        不会崩，也不会静默降级（错误来自 require 本身）。
```

## ④ io_hijack 与 scripts.zip
```
io_hijack（require/kleiloadlua 的替换）
  · 不是用 Lua 闭包换全局（那会留下 what="Lua"、nups=3、source 痕迹），
    而是从**闭包实现指针**层面装钩：game/CfunctionHook.hpp + InjectorFileHijack.cpp
    注释原文："keeps the Lua-visible object identical: same GCfunc, what="C", same upvalue count,
              same tostring and keys."                                       InjectorFileHijack.cpp:1-9
  · 策略状态放 Lua 框架自己的表：GameLuaInjector.relocations / .injectors（本 TU 只读）  :10-12
  · 重定位：filename = relocations[filename] or filename（只一层，真值替换）              :22-38
  · 一次性 afterload：run_inject(injectors[filename], module)，带 traceback，栈原样恢复    :39-...
scripts.zip
  · DisableScriptZip()：把内存里的常量 "DEV=databundles/scripts.zip" 原地改写成
    "DEV=databundles/script1.zip"（同长度）⇒ 引擎找不到打包脚本、改走散开的 scripts 目录
    DontStarveInjector.cpp:253-265，调用点 :469
  · 前提：该常量地址由签名 injector.scripts_zip 解析（模式在 core/InjectorSignatures.cpp）
  · 与 io_hijack 的关系：脚本散开是 io_hijack/relocation 能按文件名定位的前提；
    没有它，mod 脚本在 data 包内，relocations 里的文件名对不上
```

## ② 我们用不了的段
- authz 整套（`luajit_surface.lua` 是 Lua 框架 + 插件系统共生的）：我们没有隐藏需求、没有插件视图 ⇒ **不移植**；但要保留"默认 scrub、只有显式声明才发放"的**口径**（如果我们将来的 Lua 面提供 jit/ffi）。
- io_hijack 的 CfunctionHook 依赖 LuaJIT 的 GCfunc 布局（`what`/`nups` 探针）：我们用 PUC 5.1 的 `CClosure` 布局，探针要重写。
- scripts.zip 改写依赖 `DEV=databundles/scripts.zip` 这个字符串常量存在：**必须先用字符串锚确认它在本 build 里**，否则这条是空操作。

## ③ 加固动作
1. **dump 失败不静默**（硬失败 + 可读文案）：漏了就是一个稳定的 LuaJIT 指纹。
2. **原型身份 7 字段全中才转换**：漏了会把"别的 chunk 的源码"编译成字节码，返回**错误但合法**的字节码——最难查的一类。
3. **授权只认 modinfo 声明**：漏了就是"任何 mod 都能拿 jit/ffi"，等于把 VM 内部暴露给全服 mod。
4. **io 替换保留对象身份**（what/nups/tostring 不变）：漏了 mod 的 `tostring(require)` 一类探测就能看出被换过。
5. **scripts.zip 用同长度原地改写**（不改长度、不重新分配）：避免动到引擎已缓存的字符串指针。

## ④ 照抄要点
- 中间文件：`lua_ds_pucdump.h`（POD ABI）；我们的 `lj_ds_puc_dump` 注入点是**函数指针槽**，不是导出符号。
- 不变量：
  1. `string.dump` 在 LuaJIT 下**要么给真 5.1 字节码、要么报错**，绝不返回 `\x1bLJ`；
  2. 原型身份七元组全中才允许转换；
  3. 授权 = 显式声明，其余默认 scrub；
  4. io 钩子必须保留 Lua 可见对象身份；
  5. scripts.zip 改写只在**锚命中**时执行，长度不变。

---

# 汇总：派工单可直接引用的不变量（每面 3–5 条）

## #6
1. 崩溃护栏是"跳一次"，不是"永久禁用"；armed 在接管前写、清在 post-init 后。
2. 配置层序固定 `modinfo < luajit_config.json < (save|overrides) < env/cmd`，每键记录胜出来源。
3. 未知 `log_level` 保留默认并打 error（不静默关日志）。
4. master / caves 日志分文件。

## #7
1. `lua_newstate` anchor 只装一次、回滚时永不撤、trampoline 必须缓存。
2. 任一装钩失败 ⇒ 撤掉本次全部（anchor 除外）并返回失败。
3. 回滚后 `replacedTargets` 必须为空，否则拒绝下一次初始化（这是我们"启动二选一"的唯一闸门）。
4. 替换体必须能调原生（槽里回写 trampoline），否则不能上线。

## #8
1. 最小补丁集 = PUC dump 桥 + 拒绝预编译 chunk（其余=产品化，可后置）。
2. 桥缺失/编译失败 ⇒ 报错，绝不返回 LuaJIT 字节码。
3. 一次 dump 必须做原型身份校验（7 字段）。
4. 宿主服务不在 VM 内分配/释放，所有权只经 owner/release。
5. 源码缓存必须有限期清理（照抄 30s）。

## #9
1. 初始化顺序固定：Load → LoadAllInterfaces → LoadMyLuaApi → ReplaceApis → HotfixApis，任一步失败即整体失败。
2. 纯 VM 库缺失 ⇒ 降级 game（M8），不退出。
3. `api._lua_newstate` 永远是 trampoline，入口永远在钩上。
4. state 创建/关闭成对 Mark（liveState 与 ctx->luaState）。
5. 二选一必须在第一个 state 创建之前完成。

## #10
1. `string.dump` 要么真 5.1 字节码、要么报错。
2. 授权 = 显式声明（luajit_compatible），其余默认 scrub。
3. io 钩子保留 Lua 可见身份（what/nups/tostring）。
4. scripts.zip 改写只在锚命中时执行、长度不变。
5. `reader EOF 两次` 无上游依据，未验证前不得写进实现约束。

---

## 附：本笔记的证据强度
```
【实测/已读源码】 #6 的 sentinel/级联/日志全部；#7 的 ReplaceApis/ResetApis/ApplyPendingVmType 全部；
                #9 的 RequestVmType/Reinitialize/CreateState 全部；#10 的 authz/io_hijack/scripts.zip 全部
【已读文档+提交历史，未读代码】#8 的 luajit 侧补丁清单（子模块未 checkout；证据 = 提交 sha + CHANGELOG 行）
【未找到】#10 的 reader EOF 两次；#6 mod 侧清 sentinel 的 Lua 代码位置（未逐行取证）
```
