//! ArchType 的 Windows 外壳：TSF 文本服务（COM in-proc DLL）+ `archtype.exe` 工具。
//!
//! 逻辑在 `archtype-shell` / `archtype-core`，这里只做 Windows 胶水：
//! COM 注册、TSF 激活、键事件、编辑区上屏（M2）。

#![cfg(windows)]

mod candidate_window;
mod display_attr;
mod lang_bar;
pub mod paths;
pub mod register;
mod text_service;
pub mod win_util;

pub use register::{disable_profile, enable_profile, register, unregister};
pub use text_service::Factory;

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::{Interface, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    BOOL, CLASS_E_CLASSNOTAVAILABLE, E_FAIL, E_INVALIDARG, HINSTANCE, HMODULE, S_FALSE, S_OK,
};
use windows::Win32::System::Com::IClassFactory;
use windows::Win32::System::LibraryLoader::{DisableThreadLibraryCalls, GetModuleHandleW};

const DLL_PROCESS_ATTACH: u32 = 1;

static DLL_HINSTANCE: AtomicIsize = AtomicIsize::new(0);

/// 供窗口类注册等调用获取 `archtype_tsf.dll` 自身的 `HINSTANCE`（而非宿主 `.exe` 的句柄）。
pub(crate) fn dll_hinstance() -> HINSTANCE {
    let raw = DLL_HINSTANCE.load(Ordering::Relaxed);
    if raw != 0 {
        return HINSTANCE(raw as *mut c_void);
    }
    unsafe {
        GetModuleHandleW(PCWSTR::null())
            .map(|m| HINSTANCE(m.0))
            .unwrap_or_default()
    }
}

/// DLL 入口：只记录自身 `HINSTANCE` 并禁用线程 attach 通知，绝不在 loader lock 下做重操作。
///
/// # Safety
/// 由 Windows 加载器按 `DllMain` 约定调用，`hinst` 为当前模块有效句柄。
#[no_mangle]
pub unsafe extern "system" fn DllMain(hinst: HMODULE, reason: u32, _reserved: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        DLL_HINSTANCE.store(hinst.0 as isize, Ordering::Relaxed);
        let _ = unsafe { DisableThreadLibraryCalls(hinst) };
    }
    BOOL::from(true)
}

/// 文本服务的 CLSID（固定值，注册表、README、卸载脚本都用它）。
pub const CLSID_TEXTSERVICE: GUID = GUID::from_u128(0x6f2d3c1a_7b4e_4c2d_9e31_2a5b8f0c7d11);
/// 语言 profile 的 GUID（中文 zh-CN 键盘）。
pub const GUID_PROFILE: GUID = GUID::from_u128(0x4a8b2c6d_1f3e_4a9b_8c7d_2e5f6a7b8c9d);
/// 预编辑下划线显示属性 GUID（`ITfDisplayAttributeProvider`）。
pub const GUID_DISPLAY_ATTR_INPUT: GUID = GUID::from_u128(0x8c1e4a2b_9f3d_4e71_a562_7d8c9b0e1f23);
/// 任务栏输入模式语言栏按钮 GUID（`GUID_LBI_INPUTMODE`）。
pub const GUID_LBI_INPUTMODE: GUID = GUID::from_u128(0x2c77a81e_41cc_4178_a3a7_5f8a987568e6);

/// `GUID_TFCAT_TIP_KEYBOARD`（TSF 键盘输入法类别）。
pub const GUID_TEXTSERVICE_CAT: GUID = GUID::from_u128(0x34745c63_b2f0_4784_8b67_5e12c8701a31);
/// `GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT`（Windows 8/10/11 现代应用 / UWP / Edge / Windows Terminal 支持）。
pub const GUID_KEYBOARD_CAT: GUID = GUID::from_u128(0x13a016df_560b_46cd_947a_4c3af1e0e35d);
/// `GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT`（系统托盘语言栏支持）。
pub const GUID_SYSTRAY_CAT: GUID = GUID::from_u128(0x25504fb4_7bab_4bc1_9c69_cf81890f0ef5);
/// `GUID_TFCAT_TIPCAP_SECUREMODE`（安全模式支持）。
pub const GUID_SECUREMODE_CAT: GUID = GUID::from_u128(0x49d2f9ce_1f5e_11d7_a6d3_00065b84435c);
/// `GUID_TFCAT_TIPCAP_UIELEMENTENABLED`（UIElement 感知支持）。
pub const GUID_UIELEMENT_CAT: GUID = GUID::from_u128(0x49d2f9cf_1f5e_11d7_a6d3_00065b84435c);
/// `GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT`（输入模式隔间支持）。
pub const GUID_INPUTMODE_CAT: GUID = GUID::from_u128(0xccf05dd7_4a87_11d7_a6e2_00065b84435c);
/// `GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER`（预编辑显示属性提供者）。
pub const GUID_DISPLAY_ATTR_CAT: GUID = GUID::from_u128(0x046b8c80_1647_40f7_9b21_b93b81aabc1b);
/// `GUID_TFCAT_TIPCAP_COMLESS`（免 COM 激活支持，用于未显式初始化 COM 的宿主线程）。
pub const GUID_COMLESS_CAT: GUID = GUID::from_u128(0x364215d9_75bc_11d7_a6ef_00065b84435c);

/// TSF TIP 所需注册的全部标准分类 GUID。
pub const TSF_CATEGORIES: [GUID; 8] = [
    GUID_TEXTSERVICE_CAT,
    GUID_KEYBOARD_CAT,
    GUID_SYSTRAY_CAT,
    GUID_SECUREMODE_CAT,
    GUID_UIELEMENT_CAT,
    GUID_INPUTMODE_CAT,
    GUID_DISPLAY_ATTR_CAT,
    GUID_COMLESS_CAT,
];

/// COM in-proc server 工厂入口（由 Windows COM 运行时调用）。
///
/// # Safety
/// 调用方（Windows COM）必须保证非空的 `rclsid`、`riid` 指向有效 `GUID`，`ppv` 指向可写指针槽。
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    catch_unwind(AssertUnwindSafe(|| {
        if !ppv.is_null() {
            unsafe { *ppv = std::ptr::null_mut() };
        }
        if rclsid.is_null() || riid.is_null() || ppv.is_null() {
            return E_INVALIDARG;
        }
        if unsafe { *rclsid } != CLSID_TEXTSERVICE {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = Factory.into();
        unsafe { factory.query(riid, ppv) }
    }))
    .unwrap_or(E_FAIL)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    // 文本服务被 ctfmon 长期持有，不做卸载判断
    S_FALSE
}

#[no_mangle]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    catch_unwind(|| match register::register() {
        Ok(()) => S_OK,
        Err(error) => {
            win_util::log(&format!("DllUnregisterServer 失败：{error}"));
            E_FAIL
        }
    })
    .unwrap_or(E_FAIL)
}

#[no_mangle]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    catch_unwind(|| match register::unregister() {
        Ok(()) => S_OK,
        Err(error) => {
            win_util::log(&format!("DllUnregisterServer 失败：{error}"));
            E_FAIL
        }
    })
    .unwrap_or(E_FAIL)
}
