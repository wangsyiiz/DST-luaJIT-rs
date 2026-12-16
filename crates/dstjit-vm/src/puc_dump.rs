//! P1b bridge (VM side): compile source with a private PUC 5.1 state and
//! return its bytecode through the P1a slot.
//!
//! The private PUC state is never exposed to the game/VM. The callback only
//! loads (compiles) the source, finds the matching `Proto` by metadata, and
//! calls PUC's own `luaU_dump`; it never executes the chunk.

#![allow(unsafe_op_in_unsafe_fn)]

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Mutex;

use libloading::Library;

pub type LuaState = c_void;

/// Mirrors `lua_ds_puc_dump_request` from `lj_ds_pucdump.h`.
#[repr(C)]
pub struct PucDumpRequest {
    pub source: *const c_char,
    pub source_len: usize,
    pub chunkname: *const c_char,
    pub chunkname_len: usize,
    pub firstline: c_int,
    pub numparams: c_int,
    pub is_vararg: c_int,
    pub nups: c_int,
}

pub type PucDumpFn = unsafe extern "C" fn(
    l: *mut LuaState,
    req: *const PucDumpRequest,
    out: *mut *const c_char,
    out_len: *mut usize,
    ud: *mut c_void,
) -> c_int;

type LuaSetPucDump = unsafe extern "C" fn(*mut LuaState, Option<PucDumpFn>, *mut c_void);
type LuaClearPucSources = unsafe extern "C" fn(*mut LuaState);

type LuaNewState = unsafe extern "C" fn() -> *mut LuaState;
type LuaOpenLibs = unsafe extern "C" fn(*mut LuaState);
type LuaLoadBuffer =
    unsafe extern "C" fn(*mut LuaState, *const c_char, usize, *const c_char) -> c_int;
type LuaSetTop = unsafe extern "C" fn(*mut LuaState, c_int);
type LuaToString = unsafe extern "C" fn(*mut LuaState, c_int, *mut usize) -> *const c_char;
type LuaToPointer = unsafe extern "C" fn(*mut LuaState, c_int) -> *const c_void;
type LuaClose = unsafe extern "C" fn(*mut LuaState);
type LuaWriter = unsafe extern "C" fn(*mut LuaState, *const c_void, usize, *mut c_void) -> c_int;
type LuaUDump =
    unsafe extern "C" fn(*mut LuaState, *const Proto, LuaWriter, *mut c_void, c_int) -> c_int;

/// PUC 5.1 `Proto` prefix (lobject.h).
#[repr(C)]
struct Proto {
    next: *mut c_void,
    tt: u8,
    marked: u8,
    k: *mut c_void,
    code: *mut u32,
    p: *mut *mut Proto,
    lineinfo: *mut c_int,
    locvars: *mut c_void,
    upvalues: *mut *mut c_void,
    source: *mut c_void,
    sizeupvalues: c_int,
    sizek: c_int,
    sizecode: c_int,
    sizelineinfo: c_int,
    sizep: c_int,
    sizelocvars: c_int,
    linedefined: c_int,
    lastlinedefined: c_int,
    gclist: *mut c_void,
    nups: u8,
    numparams: u8,
    is_vararg: u8,
    maxstacksize: u8,
}

#[repr(C)]
struct LClosure {
    next: *mut c_void,
    tt: u8,
    marked: u8,
    is_c: u8,
    nupvalues: u8,
    gclist: *mut c_void,
    env: *mut c_void,
    p: *mut Proto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Meta {
    firstline: c_int,
    numparams: c_int,
    is_vararg: bool,
    nups: c_int,
}

struct PucApi {
    newstate: LuaNewState,
    openlibs: LuaOpenLibs,
    loadbuffer: LuaLoadBuffer,
    settop: LuaSetTop,
    tolstring: LuaToString,
    topointer: LuaToPointer,
    close: LuaClose,
    dump: LuaUDump,
}

#[derive(Debug)]
pub struct PucDumpError(pub String);

impl std::fmt::Display for PucDumpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PucDumpError {}

/// Public error type for the P1b host bridge.
pub type Error = PucDumpError;

struct Inner {
    l: *mut LuaState,
    vm_set: LuaSetPucDump,
    vm_clear: LuaClearPucSources,
    _puc_lib: Library,
    puc_state: *mut LuaState,
    api: PucApi,
    out: Vec<u8>,
    last_error: String,
    cleared: bool,
}

/// Owns the private PUC state and the registered P1a callback.
pub struct PucDumpHost {
    inner: Box<Inner>,
}

/// A loaded LuaJIT VM handle plus one state created by our code. P1a symbols
/// are resolved from `vm_lib`, never by re-opening the library by path.
pub struct VmHandle {
    l: *mut LuaState,
    vm_set: LuaSetPucDump,
    vm_clear: LuaClearPucSources,
    puc_path: PathBuf,
    host: Mutex<Option<PucDumpHost>>,
}

// The host only ever runs on the thread that owns the Lua state (the game
// serializes Lua C API calls); storing the handle behind one mutex keeps it
// alive until `CloseStateForCurrentVm`.
unsafe impl Send for VmHandle {}

impl VmHandle {
    /// # Safety
    /// `vm_lib` must be the actual loaded LuaJIT library and `l` a live state.
    pub unsafe fn new(vm_lib: &Library, l: *mut LuaState) -> Result<Self, PucDumpError> {
        Self::new_with_puc_path(vm_lib, l, default_puc_path())
    }

    /// # Safety
    /// `vm_lib` must be the actual loaded LuaJIT library and `l` a live state.
    pub unsafe fn new_with_puc_path(
        vm_lib: &Library,
        l: *mut LuaState,
        puc_path: PathBuf,
    ) -> Result<Self, PucDumpError> {
        let vm_set = *vm_lib
            .get::<LuaSetPucDump>(b"lua_ds_set_puc_dump\0")
            .map_err(|e| PucDumpError(format!("missing lua_ds_set_puc_dump: {e}")))?;
        let vm_clear = *vm_lib
            .get::<LuaClearPucSources>(b"lua_ds_clear_puc_sources\0")
            .map_err(|e| PucDumpError(format!("missing lua_ds_clear_puc_sources: {e}")))?;
        Ok(Self {
            l,
            vm_set,
            vm_clear,
            puc_path,
            host: Mutex::new(None),
        })
    }

    pub fn state(&self) -> *mut LuaState {
        self.l
    }

    pub fn take_last_error(&self) -> String {
        let mut guard = match self.host.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard
            .as_mut()
            .map(PucDumpHost::take_last_error)
            .unwrap_or_default()
    }

    /// Close the private PUC state and clear recorded sources. The P1a slot is
    /// left as the static tombstone, so old protos hit P1a's cleared-source
    /// path and new chunks fail safely.
    pub fn clear_puc_dump(&self) {
        let host = match self.host.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
        .take();
        if let Some(host) = host {
            unsafe { host.clear() };
        }
    }
}

/// Install the P1b host for a state represented by `VmHandle`.
///
/// The handle may only be built for a live state whose VM library is the one
/// that actually exported the P1a symbols. Keep the `VmHandle` (or at least
/// call [`VmHandle::clear_puc_dump`]) alive until the state is closed.
pub fn install_with_vm(vm: &VmHandle) -> Result<(), Error> {
    // Drop an older host before registering the new one, otherwise its Drop
    // would unregister the new callback.
    let old = match vm.host.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
    .take();
    drop(old);
    let host =
        unsafe { PucDumpHost::install_with_symbols(vm.l, vm.vm_set, vm.vm_clear, &vm.puc_path) }?;
    let mut slot = match vm.host.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *slot = Some(host);
    Ok(())
}

fn default_puc_path() -> PathBuf {
    if let Ok(p) = std::env::var("DSTJIT_PUC_LIB") {
        return PathBuf::from(p);
    }
    let mut candidates = Vec::new();
    candidates.push(PathBuf::from("liblua51ref-gcc9.so"));
    candidates.push(PathBuf::from("artifacts/liblua51ref-gcc9.so"));
    if let Ok(exe) = std::fs::read_link("/proc/self/exe")
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("liblua51ref-gcc9.so"));
        candidates.push(dir.join("lib64/liblua51ref-gcc9.so"));
    }
    for candidate in candidates {
        if candidate.exists() {
            return candidate;
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/liblua51ref-gcc9.so")
}

fn cstr(s: &str) -> CString {
    match CString::new(s.as_bytes()) {
        Ok(value) => value,
        Err(_) => match CString::new("<nul>") {
            Ok(value) => value,
            Err(_) => CString::default(),
        },
    }
}

impl PucDumpHost {
    /// Install the host on `L`, resolving the P1a API from the process/global
    /// symbol table.
    ///
    /// # Safety
    /// `l` must be a live LuaJIT state whose P1a patch exports
    /// `lua_ds_set_puc_dump` via `RTLD_DEFAULT`.
    pub unsafe fn install(l: *mut LuaState) -> Result<Self, PucDumpError> {
        let set = resolve_global(b"lua_ds_set_puc_dump\0")?;
        let clear = resolve_global(b"lua_ds_clear_puc_sources\0")?;
        Self::install_with_symbols(l, set, clear, &default_puc_path())
    }

    /// Install using explicitly resolved P1a symbols (used by tests and by a
    /// host that already owns the LuaJIT `Library`).
    unsafe fn install_with_symbols(
        l: *mut LuaState,
        vm_set: LuaSetPucDump,
        vm_clear: LuaClearPucSources,
        puc_path: &Path,
    ) -> Result<Self, PucDumpError> {
        if l.is_null() {
            return Err(PucDumpError("null lua_State".into()));
        }
        let lib = Library::new(puc_path)
            .map_err(|e| PucDumpError(format!("dlopen {}: {e}", puc_path.display())))?;
        let api = PucApi::load(&lib, puc_path)?;
        let puc_state = (api.newstate)();
        if puc_state.is_null() {
            return Err(PucDumpError("PUC luaL_newstate failed".into()));
        }
        (api.openlibs)(puc_state);
        let mut inner = Box::new(Inner {
            l,
            vm_set,
            vm_clear,
            _puc_lib: lib,
            puc_state,
            api,
            out: Vec::new(),
            last_error: String::new(),
            cleared: false,
        });
        let ud = (&mut *inner as *mut Inner).cast::<c_void>();
        (vm_set)(l, Some(dump_callback), ud);
        Ok(Self { inner })
    }

    /// Clear recorded sources and close the private PUC state. The P1a slot is
    /// replaced with a static tombstone so no dangling host pointer remains.
    ///
    /// # Safety
    /// The host must still be registered on a live P1a-enabled LuaJIT state.
    pub unsafe fn clear(mut self) {
        (self.inner.vm_clear)(self.inner.l);
        (self.inner.vm_set)(self.inner.l, Some(tombstone), ptr::null_mut());
        self.close_state();
        self.inner.cleared = true;
    }

    unsafe fn close_state(&mut self) {
        if !self.inner.puc_state.is_null() {
            (self.inner.api.close)(self.inner.puc_state);
            self.inner.puc_state = ptr::null_mut();
        }
    }

    pub fn take_last_error(&mut self) -> String {
        std::mem::take(&mut self.inner.last_error)
    }
}

impl Drop for PucDumpHost {
    fn drop(&mut self) {
        unsafe {
            if !self.inner.cleared {
                (self.inner.vm_set)(self.inner.l, None, ptr::null_mut());
                self.close_state();
            }
        }
    }
}

unsafe fn resolve_global<T>(name: &[u8]) -> Result<T, PucDumpError> {
    let p = libc::dlsym(ptr::null_mut(), name.as_ptr().cast());
    if p.is_null() {
        return Err(PucDumpError(format!(
            "symbol {} not found in process",
            String::from_utf8_lossy(&name[..name.len().saturating_sub(1)])
        )));
    }
    Ok(std::mem::transmute_copy(&p))
}

impl PucApi {
    unsafe fn load(lib: &Library, path: &Path) -> Result<Self, PucDumpError> {
        macro_rules! sym {
            ($name:literal, $ty:ty) => {
                *lib.get::<$ty>($name).map_err(|e| {
                    PucDumpError(format!(
                        "missing PUC symbol {}: {e}",
                        String::from_utf8_lossy(&$name[..$name.len() - 1])
                    ))
                })?
            };
        }
        let newstate = sym!(b"luaL_newstate\0", LuaNewState);
        let openlibs = sym!(b"luaL_openlibs\0", LuaOpenLibs);
        let loadbuffer = sym!(b"luaL_loadbuffer\0", LuaLoadBuffer);
        let settop = sym!(b"lua_settop\0", LuaSetTop);
        let tolstring = sym!(b"lua_tolstring\0", LuaToString);
        let topointer = sym!(b"lua_topointer\0", LuaToPointer);
        let close = sym!(b"lua_close\0", LuaClose);
        let dump = resolve_local_dump(path, newstate)?;
        Ok(Self {
            newstate,
            openlibs,
            loadbuffer,
            settop,
            tolstring,
            topointer,
            close,
            dump,
        })
    }
}

unsafe extern "C" fn dump_callback(
    _l: *mut LuaState,
    req: *const PucDumpRequest,
    out: *mut *const c_char,
    out_len: *mut usize,
    ud: *mut c_void,
) -> c_int {
    if req.is_null() || out.is_null() || out_len.is_null() || ud.is_null() {
        return -1;
    }
    let inner = &mut *(ud as *mut Inner);
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inner.handle(&*req))) {
        Ok(Ok(bytes)) => {
            inner.out = bytes;
            *out = inner.out.as_ptr().cast();
            *out_len = inner.out.len();
            0
        }
        Ok(Err(e)) => {
            inner.last_error = e.0.clone();
            log::warn!("P1b PUC dump failed: {e}");
            -1
        }
        Err(_) => {
            inner.last_error = "host callback panicked".into();
            -1
        }
    }
}

unsafe extern "C" fn tombstone(
    _l: *mut LuaState,
    _req: *const PucDumpRequest,
    _out: *mut *const c_char,
    _out_len: *mut usize,
    _ud: *mut c_void,
) -> c_int {
    -1
}

unsafe extern "C" fn write_cb(
    _l: *mut LuaState,
    p: *const c_void,
    n: usize,
    ud: *mut c_void,
) -> c_int {
    if !ud.is_null() && (!p.is_null() || n == 0) {
        let out = &mut *(ud as *mut Vec<u8>);
        out.extend_from_slice(std::slice::from_raw_parts(p.cast::<u8>(), n));
    }
    0
}

impl Inner {
    unsafe fn handle(&mut self, req: &PucDumpRequest) -> Result<Vec<u8>, PucDumpError> {
        if self.puc_state.is_null() {
            return Err(PucDumpError("private PUC state is cleared".into()));
        }
        if req.source.is_null() && req.source_len != 0 {
            return Err(PucDumpError("null source".into()));
        }
        let source = if req.source_len == 0 {
            &[][..]
        } else {
            std::slice::from_raw_parts(req.source.cast::<u8>(), req.source_len)
        };
        let name = if req.chunkname.is_null() {
            cstr("?")
        } else if req.chunkname_len != 0 {
            let bytes = std::slice::from_raw_parts(req.chunkname.cast::<u8>(), req.chunkname_len);
            CString::new(bytes).map_err(|_| PucDumpError("chunkname contains NUL".into()))?
        } else {
            cstr("?")
        };

        (self.api.settop)(self.puc_state, 0);
        let st = (self.api.loadbuffer)(
            self.puc_state,
            source.as_ptr().cast(),
            source.len(),
            name.as_ptr(),
        );
        if st != 0 {
            let msg = self.error_string();
            (self.api.settop)(self.puc_state, 0);
            return Err(PucDumpError(format!("host compile failed: {msg}")));
        }
        let func = (self.api.topointer)(self.puc_state, -1);
        if func.is_null() {
            (self.api.settop)(self.puc_state, 0);
            return Err(PucDumpError("compiled value is not a Lua function".into()));
        }
        let main = (*(func as *const LClosure)).p;
        if main.is_null() {
            (self.api.settop)(self.puc_state, 0);
            return Err(PucDumpError("compiled function has no proto".into()));
        }
        let want = Meta {
            firstline: req.firstline,
            numparams: req.numparams,
            is_vararg: req.is_vararg != 0,
            nups: req.nups,
        };
        let mut matches = Vec::new();
        collect_matches(main, want, &mut matches);
        if matches.len() != 1 {
            (self.api.settop)(self.puc_state, 0);
            return Err(PucDumpError(format!(
                "proto match count {} for {:?}",
                matches.len(),
                want
            )));
        }
        let mut bytes = Vec::new();
        let rc = (self.api.dump)(
            self.puc_state,
            matches[0],
            write_cb,
            (&mut bytes as *mut Vec<u8>).cast(),
            0,
        );
        (self.api.settop)(self.puc_state, 0);
        if rc != 0 {
            return Err(PucDumpError("PUC luaU_dump failed".into()));
        }
        Ok(bytes)
    }

    unsafe fn error_string(&self) -> String {
        let p = (self.api.tolstring)(self.puc_state, -1, ptr::null_mut());
        if p.is_null() {
            "unknown PUC error".into()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

unsafe fn collect_matches(proto: *mut Proto, want: Meta, out: &mut Vec<*mut Proto>) {
    let mut stack = vec![proto];
    while let Some(p) = stack.pop() {
        if p.is_null() {
            continue;
        }
        let p = &*p;
        let got = Meta {
            firstline: p.linedefined,
            numparams: p.numparams as c_int,
            is_vararg: p.is_vararg != 0,
            nups: p.nups as c_int,
        };
        if got == want {
            out.push(p as *const Proto as *mut Proto);
        }
        if !p.p.is_null() {
            for i in (0..p.sizep as usize).rev() {
                stack.push(*p.p.add(i));
            }
        }
    }
}

fn resolve_local_dump(path: &Path, newstate: LuaNewState) -> Result<LuaUDump, PucDumpError> {
    unsafe {
        let runtime_new = newstate as usize;
        let dump_value = elf_symbol_value(path, "luaU_dump")?;
        let new_value = elf_symbol_value(path, "luaL_newstate")?;
        let base = runtime_new
            .checked_sub(new_value as usize)
            .ok_or_else(|| PucDumpError("bad PUC symbol base".into()))?;
        let addr = base + dump_value as usize;
        Ok(std::mem::transmute_copy(&addr))
    }
}

fn read_le<const N: usize>(data: &[u8], off: usize) -> Result<[u8; N], PucDumpError> {
    let end = off
        .checked_add(N)
        .ok_or_else(|| PucDumpError("ELF offset overflow".into()))?;
    let slice = data
        .get(off..end)
        .ok_or_else(|| PucDumpError("ELF data truncated".into()))?;
    slice
        .try_into()
        .map_err(|_| PucDumpError("ELF data truncated".into()))
}

fn elf_u16(data: &[u8], off: usize) -> Result<u16, PucDumpError> {
    Ok(u16::from_le_bytes(read_le::<2>(data, off)?))
}

fn elf_u32(data: &[u8], off: usize) -> Result<u32, PucDumpError> {
    Ok(u32::from_le_bytes(read_le::<4>(data, off)?))
}

fn elf_u64(data: &[u8], off: usize) -> Result<u64, PucDumpError> {
    Ok(u64::from_le_bytes(read_le::<8>(data, off)?))
}

fn elf_symbol_value(path: &Path, want: &str) -> Result<u64, PucDumpError> {
    let data =
        std::fs::read(path).map_err(|e| PucDumpError(format!("read {}: {e}", path.display())))?;
    if data.len() < 64 || &data[..4] != b"\x7fELF" || data[4] != 2 || data[5] != 1 {
        return Err(PucDumpError("not a little-endian ELF64 file".into()));
    }
    let shoff = elf_u64(&data, 0x28)? as usize;
    let shentsize = elf_u16(&data, 0x3a)? as usize;
    let shnum = elf_u16(&data, 0x3c)? as usize;
    if shentsize < 64 || shoff.saturating_add(shentsize.saturating_mul(shnum)) > data.len() {
        return Err(PucDumpError("bad ELF section table".into()));
    }
    for i in 0..shnum {
        let o = shoff + i * shentsize;
        let sh_type = elf_u32(&data, o + 4)?;
        if sh_type != 2 {
            continue; // SHT_SYMTAB
        }
        let sh_offset = elf_u64(&data, o + 24)? as usize;
        let sh_size = elf_u64(&data, o + 32)? as usize;
        let sh_link = elf_u32(&data, o + 40)? as usize;
        if sh_link >= shnum {
            continue;
        }
        let so = shoff + sh_link * shentsize;
        let str_off = elf_u64(&data, so + 24)? as usize;
        let str_size = elf_u64(&data, so + 32)? as usize;
        if str_off
            .checked_add(str_size)
            .is_none_or(|end| end > data.len())
            || sh_offset
                .checked_add(sh_size)
                .is_none_or(|end| end > data.len())
        {
            continue;
        }
        let n = sh_size / 24;
        for j in 0..n {
            let s = sh_offset + j * 24;
            let name_off = elf_u32(&data, s)? as usize;
            if name_off >= str_size {
                continue;
            }
            let begin = str_off + name_off;
            let end = data[begin..str_off + str_size]
                .iter()
                .position(|&b| b == 0)
                .map(|p| begin + p)
                .unwrap_or(str_off + str_size);
            if &data[begin..end] == want.as_bytes() {
                return Ok(elf_u64(&data, s + 8)?);
            }
        }
    }
    Err(PucDumpError(format!("ELF symbol {want} not found")))
}

/// Default path helper re-exported for callers/tests.
pub fn puc_library_path() -> PathBuf {
    default_puc_path()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::fs;
    use std::os::raw::c_long;

    const LUA_GLOBALSINDEX: c_int = -10002;

    type NewState = unsafe extern "C" fn() -> *mut LuaState;
    type OpenLibs = unsafe extern "C" fn(*mut LuaState);
    type LoadBuffer =
        unsafe extern "C" fn(*mut LuaState, *const c_char, usize, *const c_char) -> c_int;
    type Pcall = unsafe extern "C" fn(*mut LuaState, c_int, c_int, c_int) -> c_int;
    type GetField = unsafe extern "C" fn(*mut LuaState, c_int, *const c_char) -> c_int;
    type SetField = unsafe extern "C" fn(*mut LuaState, c_int, *const c_char) -> c_int;
    type PushValue = unsafe extern "C" fn(*mut LuaState, c_int);
    type PushInteger = unsafe extern "C" fn(*mut LuaState, c_int);
    type ToInteger = unsafe extern "C" fn(*mut LuaState, c_int) -> c_long;
    type ToString = unsafe extern "C" fn(*mut LuaState, c_int, *mut usize) -> *const c_char;
    type Close = unsafe extern "C" fn(*mut LuaState);
    type Dump3 = unsafe extern "C" fn(*mut LuaState, LuaWriter, *mut c_void) -> c_int;

    fn artifact(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts")
            .join(name)
    }

    fn cs(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    struct Jit {
        _lib: Library,
        l: *mut LuaState,
        vm: VmHandle,
        loadbuffer: LoadBuffer,
        pcall: Pcall,
        getfield: GetField,
        setfield: SetField,
        pushvalue: PushValue,
        pushinteger: PushInteger,
        tointeger: ToInteger,
        tolstring: ToString,
        close: Close,
    }

    impl Jit {
        fn new() -> Result<Self, String> {
            let path = artifact("libluajit-p1a.so");
            let lib = unsafe { Library::new(&path) }
                .map_err(|e| format!("load {}: {e}", path.display()))?;
            macro_rules! sym {
                ($name:literal, $ty:ty) => {
                    *unsafe { lib.get::<$ty>($name) }.map_err(|e| {
                        format!(
                            "missing {}: {e}",
                            String::from_utf8_lossy(&$name[..$name.len() - 1])
                        )
                    })?
                };
            }
            let newstate = sym!(b"luaL_newstate\0", NewState);
            let openlibs = sym!(b"luaL_openlibs\0", OpenLibs);
            let loadbuffer = sym!(b"luaL_loadbuffer\0", LoadBuffer);
            let pcall = sym!(b"lua_pcall\0", Pcall);
            let getfield = sym!(b"lua_getfield\0", GetField);
            let setfield = sym!(b"lua_setfield\0", SetField);
            let pushvalue = sym!(b"lua_pushvalue\0", PushValue);
            let pushinteger = sym!(b"lua_pushinteger\0", PushInteger);
            let tointeger = sym!(b"lua_tointeger\0", ToInteger);
            let tolstring = sym!(b"lua_tolstring\0", ToString);
            let close = sym!(b"lua_close\0", Close);
            let l = unsafe { newstate() };
            if l.is_null() {
                return Err("luaL_newstate failed".into());
            }
            unsafe { openlibs(l) };
            let vm =
                unsafe { VmHandle::new_with_puc_path(&lib, l, artifact("liblua51ref-gcc9.so")) }
                    .map_err(|e| e.to_string())?;
            Ok(Self {
                _lib: lib,
                l,
                vm,
                loadbuffer,
                pcall,
                getfield,
                setfield,
                pushvalue,
                pushinteger,
                tointeger,
                tolstring,
                close,
            })
        }

        unsafe fn load(&self, src: &[u8], name: &str) -> Result<(), String> {
            let n = cs(name);
            let st = (self.loadbuffer)(self.l, src.as_ptr().cast(), src.len(), n.as_ptr());
            if st != 0 {
                return Err(self.error());
            }
            Ok(())
        }

        unsafe fn exec(&self, nresults: c_int) -> Result<(), String> {
            let st = (self.pcall)(self.l, 0, nresults, 0);
            if st != 0 {
                return Err(self.error());
            }
            Ok(())
        }

        unsafe fn dump_at(&self, idx: c_int) -> Result<Vec<u8>, String> {
            let string = cs("string");
            let dump = cs("dump");
            (self.getfield)(self.l, LUA_GLOBALSINDEX, string.as_ptr());
            (self.getfield)(self.l, -1, dump.as_ptr());
            (self.pushvalue)(self.l, idx);
            let st = (self.pcall)(self.l, 1, 1, 0);
            if st != 0 {
                return Err(self.error());
            }
            let mut n = 0usize;
            let p = (self.tolstring)(self.l, -1, &mut n);
            if p.is_null() {
                return Err("string.dump returned non-string".into());
            }
            Ok(std::slice::from_raw_parts(p.cast::<u8>(), n).to_vec())
        }

        unsafe fn error(&self) -> String {
            let p = (self.tolstring)(self.l, -1, ptr::null_mut());
            if p.is_null() {
                "unknown Lua error".into()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }

        unsafe fn set_global_int(&self, name: &str, v: c_int) {
            let n = cs(name);
            (self.pushinteger)(self.l, v);
            (self.setfield)(self.l, LUA_GLOBALSINDEX, n.as_ptr());
        }

        unsafe fn get_global_int(&self, name: &str) -> c_long {
            let n = cs(name);
            (self.getfield)(self.l, LUA_GLOBALSINDEX, n.as_ptr());
            (self.tointeger)(self.l, -1)
        }
    }

    impl Drop for Jit {
        fn drop(&mut self) {
            self.vm.clear_puc_dump();
            unsafe { (self.close)(self.l) };
        }
    }

    struct Puc {
        _lib: Library,
        l: *mut LuaState,
        loadbuffer: LoadBuffer,
        pcall: Pcall,
        pushinteger: PushInteger,
        tolstring: ToString,
        close: Close,
        dump: Dump3,
    }

    impl Puc {
        fn new() -> Result<Self, String> {
            let path = artifact("liblua51ref-gcc9.so");
            let lib = unsafe { Library::new(&path) }
                .map_err(|e| format!("load {}: {e}", path.display()))?;
            macro_rules! sym {
                ($name:literal, $ty:ty) => {
                    *unsafe { lib.get::<$ty>($name) }.map_err(|e| {
                        format!(
                            "missing {}: {e}",
                            String::from_utf8_lossy(&$name[..$name.len() - 1])
                        )
                    })?
                };
            }
            let newstate = sym!(b"luaL_newstate\0", NewState);
            let openlibs = sym!(b"luaL_openlibs\0", OpenLibs);
            let loadbuffer = sym!(b"luaL_loadbuffer\0", LoadBuffer);
            let pcall = sym!(b"lua_pcall\0", Pcall);
            let pushinteger = sym!(b"lua_pushinteger\0", PushInteger);
            let tolstring = sym!(b"lua_tolstring\0", ToString);
            let close = sym!(b"lua_close\0", Close);
            let dump = sym!(b"lua_dump\0", Dump3);
            let l = unsafe { newstate() };
            if l.is_null() {
                return Err("PUC luaL_newstate failed".into());
            }
            unsafe { openlibs(l) };
            Ok(Self {
                _lib: lib,
                l,
                loadbuffer,
                pcall,
                pushinteger,
                tolstring,
                close,
                dump,
            })
        }

        unsafe fn load(&self, src: &[u8], name: &str) -> Result<(), String> {
            let n = cs(name);
            let st = (self.loadbuffer)(self.l, src.as_ptr().cast(), src.len(), n.as_ptr());
            if st != 0 {
                return Err(self.error());
            }
            Ok(())
        }

        unsafe fn exec(&self) -> Result<(), String> {
            let st = (self.pcall)(self.l, 0, 1, 0);
            if st != 0 {
                return Err(self.error());
            }
            Ok(())
        }

        unsafe fn dump_top(&self) -> Result<Vec<u8>, String> {
            let mut out = Vec::new();
            let rc = (self.dump)(self.l, write_cb, (&mut out as *mut Vec<u8>).cast());
            if rc != 0 {
                return Err("PUC lua_dump failed".into());
            }
            Ok(out)
        }

        unsafe fn error(&self) -> String {
            let p = (self.tolstring)(self.l, -1, ptr::null_mut());
            if p.is_null() {
                "unknown PUC error".into()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    impl Drop for Puc {
        fn drop(&mut self) {
            unsafe { (self.close)(self.l) };
        }
    }

    #[test]
    fn samples_match_puc_byte_for_byte() {
        let samples = [
            ("return 1", false),
            (
                "return function(a,b) local function inner() return a end return inner end",
                true,
            ),
            ("local x=41\nreturn function(a) return a+x end", true),
        ];
        for (i, (src, execute)) in samples.iter().enumerate() {
            let jit = Jit::new().unwrap();
            install_with_vm(&jit.vm).unwrap();
            let name = format!("@p1b{i}");
            unsafe {
                jit.load(src.as_bytes(), &name).unwrap();
                if *execute {
                    jit.exec(1).unwrap();
                }
                let got = jit.dump_at(1).unwrap();
                assert!(!got.is_empty());

                let puc = Puc::new().unwrap();
                puc.load(src.as_bytes(), &name).unwrap();
                if *execute {
                    puc.exec().unwrap();
                }
                let want = puc.dump_top().unwrap();
                assert_eq!(got, want, "sample {i} differs");
                assert_eq!(&got[..4], b"\x1bLua", "sample {i} is not PUC bytecode");
                let out = std::env::temp_dir().join(format!("dstjit-p1b-sample-{i}.luac"));
                fs::write(&out, &got).unwrap();
                eprintln!("sample {i}: {} bytes -> {}", got.len(), out.display());
            }
        }
    }

    #[test]
    fn install_dump_then_clear_same_function_is_safe() {
        let jit = Jit::new().unwrap();
        install_with_vm(&jit.vm).unwrap();
        let src = b"local x=7\nreturn function() return x end";
        unsafe {
            jit.load(src, "@accept").unwrap();
            jit.exec(1).unwrap();
            let dumped = jit.dump_at(1).unwrap();
            assert_eq!(
                &dumped[..4],
                b"\x1bLua",
                "install did not yield PUC bytecode"
            );

            let puc = Puc::new().unwrap();
            puc.load(src, "@accept").unwrap();
            puc.exec().unwrap();
            let want = puc.dump_top().unwrap();
            assert_eq!(dumped, want, "installed host did not match PUC lua_dump");

            jit.vm.clear_puc_dump();
            let err = jit.dump_at(1).unwrap_err();
            assert!(
                err.contains("source unavailable") || err.contains("host callback error"),
                "unexpected clear error: {err}"
            );
            assert!(
                !err.contains('\u{1b}'),
                "clear error leaked bytecode: {err}"
            );
        }
    }

    #[test]
    fn missing_bridge_errors_instead_of_leaking_luajit_bytecode() {
        let jit = Jit::new().unwrap();
        // Deliberately do not call install_with_vm: P1a must refuse.
        unsafe {
            jit.load(b"return function() return 1 end", "@nobridge")
                .unwrap();
            jit.exec(1).unwrap();
            let err = jit.dump_at(1).unwrap_err();
            assert!(err.contains("bridge unavailable"), "{err}");
            assert!(!err.contains('\u{1b}'), "leaked bytecode: {err}");
        }
    }

    #[test]
    fn ambiguous_proto_tuple_is_rejected() {
        let jit = Jit::new().unwrap();
        install_with_vm(&jit.vm).unwrap();
        let src = b"local a=function() return 1 end local b=function() return 2 end return a";
        unsafe {
            jit.load(src, "@ambig").unwrap();
            jit.exec(1).unwrap();
            let err = jit.dump_at(1).unwrap_err();
            assert!(err.contains("host callback error"), "{err}");
            assert!(!err.contains('\u{1b}'), "error leaked binary: {err}");
            let reason = jit.vm.take_last_error();
            assert!(reason.contains("proto match count 2"), "{reason}");
        }
    }

    #[test]
    fn nested_inner_function_matches_inner_proto() {
        let jit = Jit::new().unwrap();
        install_with_vm(&jit.vm).unwrap();
        let src = b"return function(a)\n local function inner() return a end\n return inner\nend";
        unsafe {
            jit.load(src, "@nested-inner").unwrap();
            jit.exec(1).unwrap(); // outer function
            (jit.pushinteger)(jit.l, 7);
            assert_eq!((jit.pcall)(jit.l, 1, 1, 0), 0, "outer call failed");
            let got = jit.dump_at(1).unwrap();
            assert_eq!(&got[..4], b"\x1bLua");

            let puc = Puc::new().unwrap();
            puc.load(src, "@nested-inner").unwrap();
            puc.exec().unwrap(); // outer function
            (puc.pushinteger)(puc.l, 7);
            assert_eq!((puc.pcall)(puc.l, 1, 1, 0), 0, "PUC outer call failed");
            let want = puc.dump_top().unwrap();
            assert_eq!(got, want);
            let out = std::env::temp_dir().join("dstjit-p1b-sample-3.luac");
            fs::write(&out, &got).unwrap();
            eprintln!("sample 3: {} bytes -> {}", got.len(), out.display());
        }
    }

    #[test]
    fn zero_match_and_compile_failure_are_errors() {
        let jit = Jit::new().unwrap();
        install_with_vm(&jit.vm).unwrap();
        let src = b"return 1";
        let name = cs("@zero");
        let req = PucDumpRequest {
            source: src.as_ptr().cast(),
            source_len: src.len(),
            chunkname: name.as_ptr(),
            chunkname_len: name.as_bytes().len(),
            firstline: 999,
            numparams: 0,
            is_vararg: 1,
            nups: 0,
        };
        unsafe {
            let mut guard = jit.vm.host.lock().unwrap();
            let host = guard.as_mut().unwrap();
            let err = host.inner.handle(&req).unwrap_err();
            assert!(err.to_string().contains("proto match count 0"), "{err}");

            let bad = b"function (";
            let req_bad = PucDumpRequest {
                source: bad.as_ptr().cast(),
                source_len: bad.len(),
                chunkname: name.as_ptr(),
                chunkname_len: name.as_bytes().len(),
                firstline: 0,
                numparams: 0,
                is_vararg: 1,
                nups: 0,
            };
            let err = host.inner.handle(&req_bad).unwrap_err();
            assert!(err.to_string().contains("host compile failed"), "{err}");
        }
    }

    #[test]
    fn clear_closes_private_state_and_keeps_main_isolated() {
        let jit = Jit::new().unwrap();
        let src = b"local x=1\nreturn function() return x end";
        install_with_vm(&jit.vm).unwrap();
        unsafe {
            jit.load(src, "@clear").unwrap();
            jit.exec(1).unwrap();
            jit.set_global_int("keep_marker", 4242);
            let first = jit.dump_at(1).unwrap();
            assert_eq!(&first[..4], b"\x1bLua");
            jit.vm.clear_puc_dump();
            let err = jit.dump_at(1).unwrap_err();
            assert!(err.contains("source unavailable"), "{err}");
            assert!(!err.contains('\u{1b}'), "clear error leaked binary: {err}");
            assert_eq!(jit.get_global_int("keep_marker"), 4242);
        }
    }
}
