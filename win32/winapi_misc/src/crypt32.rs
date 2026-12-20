//! crypt32.dll: certificates aren't available (nothing creates certificate contexts).

#![allow(non_snake_case, unused_variables)]

use runtime::Context;

#[win32_derive::dllexport]
pub fn CertFreeCertificateContext(_ctx: &mut Context, pCertContext: u32) -> bool {
    true
}
