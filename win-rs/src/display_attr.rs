//! TSF 预编辑下划线显示属性（`ITfDisplayAttributeProvider`）。
//!
//! 没有 DisplayAttribute 时，Notepad、Word、Edge、VS Code 等宿主对正在输入的拼音
//! 不会画下划线（用户分不清哪些字还在组合中、哪些已经上屏）。这里提供一个标准的
//! 虚线下划线属性（`TF_LS_DOT` / `TF_ATTR_INPUT`），让宿主按系统原生样式高亮组合区。

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};

use windows::core::{implement, Result, BSTR, GUID};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, FALSE, S_FALSE};
use windows::Win32::UI::TextServices::{
    IEnumTfDisplayAttributeInfo, IEnumTfDisplayAttributeInfo_Impl, ITfDisplayAttributeInfo,
    ITfDisplayAttributeInfo_Impl, TF_ATTR_INPUT, TF_CT_NONE, TF_DA_COLOR, TF_DISPLAYATTRIBUTE,
    TF_LS_DOT,
};

use crate::GUID_DISPLAY_ATTR_INPUT;

/// 预编辑输入态显示属性（虚线下划线，跟随宿主前景色/背景色）。
#[implement(ITfDisplayAttributeInfo)]
pub(crate) struct InputDisplayAttr;

impl ITfDisplayAttributeInfo_Impl for InputDisplayAttr_Impl {
    fn GetGUID(&self) -> Result<GUID> {
        Ok(GUID_DISPLAY_ATTR_INPUT)
    }

    fn GetDescription(&self) -> Result<BSTR> {
        catch_unwind(AssertUnwindSafe(|| Ok(BSTR::from("ArchType 输入组合"))))
            .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn GetAttributeInfo(&self, pda: *mut TF_DISPLAYATTRIBUTE) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            if pda.is_null() {
                return Err(E_INVALIDARG.into());
            }
            unsafe {
                *pda = TF_DISPLAYATTRIBUTE {
                    crText: TF_DA_COLOR {
                        r#type: TF_CT_NONE,
                        ..Default::default()
                    },
                    crBk: TF_DA_COLOR {
                        r#type: TF_CT_NONE,
                        ..Default::default()
                    },
                    lsStyle: TF_LS_DOT,
                    fBoldLine: FALSE,
                    crLine: TF_DA_COLOR {
                        r#type: TF_CT_NONE,
                        ..Default::default()
                    },
                    bAttr: TF_ATTR_INPUT,
                };
            }
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn SetAttributeInfo(&self, _pda: *const TF_DISPLAYATTRIBUTE) -> Result<()> {
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        Ok(())
    }
}

/// 单元素枚举器，列出 ArchType 提供的全部显示属性。
#[implement(IEnumTfDisplayAttributeInfo)]
pub(crate) struct EnumDisplayAttr {
    index: Cell<u32>,
}

impl EnumDisplayAttr {
    pub(crate) fn new() -> Self {
        Self {
            index: Cell::new(0),
        }
    }
}

impl IEnumTfDisplayAttributeInfo_Impl for EnumDisplayAttr_Impl {
    fn Clone(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        catch_unwind(AssertUnwindSafe(|| {
            let cloned = EnumDisplayAttr {
                index: Cell::new(self.this.index.get()),
            };
            Ok(cloned.into())
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn Next(
        &self,
        ulcount: u32,
        rginfo: *mut Option<ITfDisplayAttributeInfo>,
        pcfetched: *mut u32,
    ) -> Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            if ulcount == 0 {
                if !pcfetched.is_null() {
                    unsafe { *pcfetched = 0 };
                }
                return Ok(());
            }
            if rginfo.is_null() {
                return Err(E_INVALIDARG.into());
            }
            let cur = self.this.index.get();
            if cur == 0 {
                let item: ITfDisplayAttributeInfo = InputDisplayAttr.into();
                unsafe {
                    *rginfo = Some(item);
                    if !pcfetched.is_null() {
                        *pcfetched = 1;
                    }
                }
                self.this.index.set(1);
                if ulcount == 1 {
                    Ok(())
                } else {
                    Err(windows::core::Error::from(S_FALSE))
                }
            } else {
                if !pcfetched.is_null() {
                    unsafe { *pcfetched = 0 };
                }
                Err(windows::core::Error::from(S_FALSE))
            }
        }))
        .unwrap_or_else(|_| Err(E_FAIL.into()))
    }

    fn Reset(&self) -> Result<()> {
        self.this.index.set(0);
        Ok(())
    }

    fn Skip(&self, ulcount: u32) -> Result<()> {
        let next = self.this.index.get().saturating_add(ulcount).min(1);
        self.this.index.set(next);
        Ok(())
    }
}
