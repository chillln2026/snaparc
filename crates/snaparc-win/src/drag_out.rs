//! Native Windows 10 OLE `DoDragDrop` drag-out engine (`IDataObject` + `IDropSource`).
//!
//! Allows dragging files/folders directly out of SnapArc's virtual browser onto the
//! Windows Desktop or any Explorer window via `CF_HDROP`.

#[cfg(windows)]
mod imp {
    use snaparc_core::{SnapError, SnapResult};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use windows::Win32::Foundation::{
        DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
        DV_E_FORMATETC, E_NOTIMPL, HGLOBAL, S_FALSE, S_OK,
    };
    use windows::Win32::System::Com::{
        DVASPECT_CONTENT, FORMATETC, IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC,
        IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
    };
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows::Win32::System::Ole::{
        CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DoDragDrop, IDropSource,
        IDropSource_Impl, OleInitialize, OleUninitialize,
    };
    use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
    use windows::Win32::UI::Shell::DROPFILES;
    use windows::core::{BOOL, HRESULT, implement};

    #[implement(IDataObject)]
    struct HdropDataObject {
        paths: Vec<PathBuf>,
    }

    impl HdropDataObject {
        fn build_hdrop_hglobal(&self) -> windows::core::Result<HGLOBAL> {
            // DROPFILES header followed by double-null-terminated UTF-16 file list
            let mut wide_list: Vec<u16> = Vec::new();
            for p in &self.paths {
                let s = p.to_string_lossy();
                let clean = s.strip_prefix(r"\\?\").unwrap_or(&s);
                wide_list.extend(OsStr::new(clean).encode_wide());
                wide_list.push(0);
            }
            wide_list.push(0);

            let header_size = std::mem::size_of::<DROPFILES>();
            let total_bytes = header_size + wide_list.len() * std::mem::size_of::<u16>();

            unsafe {
                let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes)?;
                let ptr = GlobalLock(hmem);
                if ptr.is_null() {
                    return Err(windows::core::Error::from_thread());
                }

                let df = ptr as *mut DROPFILES;
                (*df).pFiles = header_size as u32;
                (*df).fWide = BOOL(1);

                let dst = (ptr as *mut u8).add(header_size) as *mut u16;
                std::ptr::copy_nonoverlapping(wide_list.as_ptr(), dst, wide_list.len());
                let _ = GlobalUnlock(hmem);
                Ok(hmem)
            }
        }

        fn matches_hdrop(fmt: *const FORMATETC) -> bool {
            if fmt.is_null() {
                return false;
            }
            unsafe {
                let f = &*fmt;
                f.cfFormat == CF_HDROP.0
                    && (f.tymed & (TYMED_HGLOBAL.0 as u32)) != 0
                    && f.dwAspect == DVASPECT_CONTENT.0
            }
        }
    }

    impl IDataObject_Impl for HdropDataObject_Impl {
        fn GetData(&self, pformatetcin: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
            if !HdropDataObject::matches_hdrop(pformatetcin) {
                return Err(windows::core::Error::from(DV_E_FORMATETC));
            }
            let hglobal = self.build_hdrop_hglobal()?;
            Ok(STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: hglobal },
                pUnkForRelease: std::mem::ManuallyDrop::new(None),
            })
        }

        fn GetDataHere(
            &self,
            _pformatetc: *const FORMATETC,
            _pmedium: *mut STGMEDIUM,
        ) -> windows::core::Result<()> {
            Err(windows::core::Error::from(E_NOTIMPL))
        }

        fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
            if HdropDataObject::matches_hdrop(pformatetc) {
                S_OK
            } else {
                DV_E_FORMATETC
            }
        }

        fn GetCanonicalFormatEtc(
            &self,
            _pformatectin: *const FORMATETC,
            pformatetcout: *mut FORMATETC,
        ) -> HRESULT {
            if !pformatetcout.is_null() {
                unsafe {
                    (*pformatetcout).ptd = std::ptr::null_mut();
                }
            }
            DATA_S_SAMEFORMATETC
        }

        fn SetData(
            &self,
            _pformatetc: *const FORMATETC,
            _pmedium: *const STGMEDIUM,
            _frelease: BOOL,
        ) -> windows::core::Result<()> {
            Err(windows::core::Error::from(E_NOTIMPL))
        }

        fn EnumFormatEtc(&self, _dwdirection: u32) -> windows::core::Result<IEnumFORMATETC> {
            Err(windows::core::Error::from(E_NOTIMPL))
        }

        fn DAdvise(
            &self,
            _pformatetc: *const FORMATETC,
            _advf: u32,
            _padvsink: windows_core::Ref<'_, IAdviseSink>,
        ) -> windows::core::Result<u32> {
            Err(windows::core::Error::from(E_NOTIMPL))
        }

        fn DUnadvise(&self, _dwconnection: u32) -> windows::core::Result<()> {
            Err(windows::core::Error::from(E_NOTIMPL))
        }

        fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
            Err(windows::core::Error::from(E_NOTIMPL))
        }
    }

    #[implement(IDropSource)]
    struct SimpleDropSource;

    impl IDropSource_Impl for SimpleDropSource_Impl {
        fn QueryContinueDrag(
            &self,
            fescapepressed: BOOL,
            grfkeystate: MODIFIERKEYS_FLAGS,
        ) -> HRESULT {
            if fescapepressed.as_bool() {
                return DRAGDROP_S_CANCEL;
            }
            if (grfkeystate.0 & MK_LBUTTON.0) == 0 {
                return DRAGDROP_S_DROP;
            }
            S_OK
        }

        fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
            DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    /// Initiate a synchronous Windows OLE drag-and-drop operation for the given files/folders.
    /// Returns `Ok(true)` if the user completed the drop onto a target window (e.g. Explorer/Desktop).
    pub fn start_ole_file_drag(paths: Vec<PathBuf>) -> SnapResult<bool> {
        if paths.is_empty() {
            return Ok(false);
        }
        unsafe {
            let ole_inited = OleInitialize(None).is_ok();
            let data_obj: IDataObject = HdropDataObject { paths }.into();
            let drop_src: IDropSource = SimpleDropSource.into();
            let mut effect = DROPEFFECT(0);

            let hr = DoDragDrop(
                &data_obj,
                &drop_src,
                DROPEFFECT_COPY | DROPEFFECT_MOVE,
                &mut effect,
            );

            if ole_inited {
                OleUninitialize();
            }

            if hr == DRAGDROP_S_DROP {
                Ok(effect.0 != 0)
            } else if hr == DRAGDROP_S_CANCEL || hr == S_FALSE {
                Ok(false)
            } else {
                Err(SnapError::Backend(format!("DoDragDrop returned {hr:?}")))
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use snaparc_core::SnapResult;
    use std::path::PathBuf;

    pub fn start_ole_file_drag(_paths: Vec<PathBuf>) -> SnapResult<bool> {
        Ok(false)
    }
}

pub use imp::start_ole_file_drag;
