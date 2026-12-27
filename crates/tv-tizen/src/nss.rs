//! Trust one more CA in an NSS database. Tizen's web engine (chromium-efl)
//! keeps the owner's in `~/.pki/nssdb`, shared by every web app; `/etc/ssl`
//! means nothing to it.
//!
//! NSS state is global to a process and other processes have the database
//! open, so call this from a short-lived process, one call each. The library
//! is loaded at run time: only that process needs it.

use crate::c_string;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_uint, c_ulong, c_void};
use std::ptr;

const NSS_INIT_NOMODDB: c_uint = 0x4;
const NSS_INIT_NOROOTINIT: c_uint = 0x10;
/// `certutil -t C,,`: a trusted CA for TLS servers, nothing else.
const TRUSTED_SERVER_CA: Trust = Trust {
    ssl: (1 << 3) | (1 << 4),
    email: 0,
    object_signing: 0,
};

#[repr(C)]
#[derive(Default, PartialEq)]
struct Trust {
    ssl: c_uint,
    email: c_uint,
    object_signing: c_uint,
}

#[repr(C)]
struct Item {
    kind: c_uint,
    data: *const u8,
    length: c_uint,
}

impl Item {
    /// Borrows `data`: only for the duration of a call.
    fn new(data: &[u8]) -> Self {
        Self {
            kind: 0,
            data: data.as_ptr(),
            length: data.len() as c_uint,
        }
    }
}

macro_rules! library {
    ($($name:ident: fn($($argument:ty),*) $(-> $result:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Library { $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)* }

        impl Library {
            fn load() -> Result<Self, String> {
                let handle = unsafe { libc::dlopen(c"libnss3.so".as_ptr(), libc::RTLD_NOW) };
                if handle.is_null() {
                    return Err("libnss3.so cannot be loaded".into());
                }
                Ok(Self { $($name: {
                    let name = concat!(stringify!($name), "\0");
                    let symbol = unsafe { libc::dlsym(handle, name.as_ptr().cast()) };
                    if symbol.is_null() {
                        return Err(format!("libnss3.so has no {}", stringify!($name)));
                    }
                    // SAFETY: the signature is the one in NSS's headers.
                    unsafe {
                        std::mem::transmute::<
                            *mut c_void,
                            unsafe extern "C" fn($($argument),*) $(-> $result)?,
                        >(symbol)
                    }
                },)* })
            }
        }
    };
}

library! {
    NSS_Initialize: fn(*const c_char, *const c_char, *const c_char, *const c_char, c_uint) -> c_int;
    NSS_Shutdown: fn() -> c_int;
    PORT_GetError: fn() -> c_int;
    PK11_GetInternalKeySlot: fn() -> *mut c_void;
    PK11_NeedLogin: fn(*mut c_void) -> c_int;
    PK11_CheckUserPassword: fn(*mut c_void, *const c_char) -> c_int;
    PK11_FreeSlot: fn(*mut c_void);
    PK11_ImportCert: fn(*mut c_void, *mut c_void, c_ulong, *const c_char, c_int) -> c_int;
    PK11_FindCertFromNickname: fn(*const c_char, *mut c_void) -> *mut c_void;
    CERT_GetDefaultCertDB: fn() -> *mut c_void;
    CERT_FindCertByDERCert: fn(*mut c_void, *const Item) -> *mut c_void;
    CERT_NewTempCertificate: fn(*mut c_void, *const Item, *const c_char, c_int, c_int) -> *mut c_void;
    CERT_GetCertTrust: fn(*const c_void, *mut Trust) -> c_int;
    CERT_ChangeCertTrust: fn(*mut c_void, *mut c_void, *const Trust) -> c_int;
    CERT_DestroyCertificate: fn(*mut c_void);
    SEC_DeletePermCertificate: fn(*mut c_void) -> c_int;
}

impl Library {
    fn error(&self, what: &str) -> String {
        format!("{what}: NSS error {}", unsafe { (self.PORT_GetError)() })
    }

    fn check(&self, status: c_int, what: &str) -> Result<(), String> {
        if status == 0 {
            Ok(())
        } else {
            Err(self.error(what))
        }
    }

    unsafe fn trusts(&self, der: &[u8]) -> bool {
        let found = (self.CERT_FindCertByDERCert)((self.CERT_GetDefaultCertDB)(), &Item::new(der));
        if found.is_null() {
            return false;
        }
        let mut trust = Trust::default();
        let known = (self.CERT_GetCertTrust)(found, &mut trust) == 0;
        (self.CERT_DestroyCertificate)(found);
        known && trust.ssl & TRUSTED_SERVER_CA.ssl == TRUSTED_SERVER_CA.ssl
    }

    unsafe fn delete(&self, nickname: &CStr) -> Result<(), String> {
        // One per renewal; the bound only stops a delete that has no effect.
        for _ in 0..16 {
            let found = (self.PK11_FindCertFromNickname)(nickname.as_ptr(), ptr::null_mut());
            if found.is_null() {
                return Ok(());
            }
            let status = (self.SEC_DeletePermCertificate)(found);
            let error = self.error("delete the certificate");
            (self.CERT_DestroyCertificate)(found);
            if status != 0 {
                return Err(error);
            }
        }
        Err("the certificate comes back after deleting it".into())
    }

    unsafe fn import(&self, slot: *mut c_void, nickname: &CStr, der: &[u8]) -> Result<(), String> {
        let certificate = (self.CERT_NewTempCertificate)(
            (self.CERT_GetDefaultCertDB)(),
            &Item::new(der),
            ptr::null(),
            0,
            1, // copy the DER
        );
        if certificate.is_null() {
            return Err(self.error("read the certificate"));
        }
        let result = self
            .check(
                (self.PK11_ImportCert)(slot, certificate, 0, nickname.as_ptr(), 0),
                "import the certificate",
            )
            .and_then(|()| {
                self.check(
                    (self.CERT_ChangeCertTrust)(
                        (self.CERT_GetDefaultCertDB)(),
                        certificate,
                        &TRUSTED_SERVER_CA,
                    ),
                    "trust the certificate",
                )
            });
        (self.CERT_DestroyCertificate)(certificate);
        result
    }
}

/// Make `nickname` in the database at `directory` the CA `der`, trusted for
/// TLS servers, or remove it (`None`). An existing database only: the web
/// engine makes its own.
pub fn set_ca(directory: &str, nickname: &str, der: Option<&[u8]>) -> Result<(), String> {
    let nss = Library::load()?;
    let (config, name) = (c_string(&format!("sql:{directory}"))?, c_string(nickname)?);
    unsafe {
        nss.check(
            (nss.NSS_Initialize)(
                config.as_ptr(),
                c"".as_ptr(),
                c"".as_ptr(),
                c"".as_ptr(),
                NSS_INIT_NOMODDB | NSS_INIT_NOROOTINIT,
            ),
            "open the certificate database",
        )?;
        let slot = (nss.PK11_GetInternalKeySlot)();
        let result = if slot.is_null() {
            Err(nss.error("certificate database slot"))
        } else {
            // The web engine sets an empty password.
            let login = if (nss.PK11_NeedLogin)(slot) != 0 {
                nss.check(
                    (nss.PK11_CheckUserPassword)(slot, c"".as_ptr()),
                    "unlock the certificate database",
                )
            } else {
                Ok(())
            };
            let result = login.and_then(|()| match der {
                Some(der) if nss.trusts(der) => Ok(()),
                Some(der) => nss
                    .delete(&name)
                    .and_then(|()| nss.import(slot, &name, der)),
                None => nss.delete(&name),
            });
            (nss.PK11_FreeSlot)(slot);
            result
        };
        (nss.NSS_Shutdown)();
        result
    }
}
