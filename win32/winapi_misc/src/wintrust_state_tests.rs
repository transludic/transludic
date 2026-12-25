//! Unit tests for wintrust WinVerifyTrustEx, hWVTStateData lifecycle, and WTHelper* APIs.

use super::*;

const GENERIC_VERIFY_V2: [u8; 16] = guid(
    0x00aac56b,
    0xcd44,
    0x11d0,
    [0x8c, 0xc2, 0x00, 0xc0, 0x4f, 0xc2, 0x95, 0xee],
);

#[test]
fn verify_ex_state_data_and_close() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::verify_ex_state_data_and_close"),
        || {
            let dir =
                std::env::temp_dir().join(format!("wintrust-state-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let mut pe = vec![0u8; 0x200];
            pe[0..2].copy_from_slice(b"MZ");
            pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
            pe[0x40..0x44].copy_from_slice(b"PE\0\0");
            pe[0x58..0x5a].copy_from_slice(&0x10bu16.to_le_bytes());
            std::fs::write(dir.join("unsigned.exe"), &pe).unwrap();

            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);

            let (action_id, data, file, path, sig_settings) =
                (0x1800, 0x2000, 0x2100, 0x2200, 0x2400);
            crate::guest::write_bytes(&mut ctx.memory, action_id, &GENERIC_VERIFY_V2);
            let w: Vec<u8> = "C:\\unsigned.exe"
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, path, &w);
            ctx.memory.write::<u32>(file, 16);
            ctx.memory
                .write::<u32>(file.wrapping_add(WFI_FILE_PATH), path);

            ctx.memory.write::<u32>(data, 52); // cbStruct including pSignatureSettings
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_UNION_CHOICE), WTD_CHOICE_FILE);
            ctx.memory.write::<u32>(data.wrapping_add(WTD_FILE), file);
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_VERIFY);
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_DATA), 0);
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_SIGNATURE_SETTINGS), sig_settings);

            // WinVerifyTrustEx with INVALID_HANDLE_VALUE populates hWVTStateData even on failure.
            crate::kernel32::set_last_error(0xdead_beef);
            let hr = WinVerifyTrustEx(&mut ctx, u32::MAX, action_id, data);
            assert_eq!(hr, TRUST_E_NOSIGNATURE);
            assert_eq!(crate::kernel32::last_error(), TRUST_E_NOSIGNATURE);

            let hstate = ctx.memory.read::<u32>(data.wrapping_add(WTD_STATE_DATA));
            assert_ne!(hstate, 0);
            let prov = WTHelperProvDataFromStateData(&mut ctx, hstate);
            assert_eq!(prov, hstate);
            assert_eq!(
                ctx.memory.read::<u32>(prov.wrapping_add(CPD_CB_STRUCT)),
                CRYPT_PROVIDER_DATA_SIZE
            );
            assert_eq!(
                ctx.memory
                    .read::<u32>(prov.wrapping_add(CPD_P_WINTRUST_DATA)),
                data
            );
            assert_eq!(
                ctx.memory.read::<u32>(prov.wrapping_add(CPD_H_WND_PARENT)),
                u32::MAX
            );
            assert_eq!(
                ctx.memory.read::<u32>(prov.wrapping_add(CPD_PG_ACTION_ID)),
                action_id
            );
            assert_eq!(
                ctx.memory
                    .read::<u32>(prov.wrapping_add(CPD_DW_FINAL_ERROR)),
                TRUST_E_NOSIGNATURE
            );
            assert_eq!(
                ctx.memory
                    .read::<u32>(prov.wrapping_add(CPD_P_SIG_SETTINGS)),
                sig_settings
            );

            // WTD_STATEACTION_CLOSE frees the state, clears hWVTStateData, and preserves LastError.
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_CLOSE);
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(WinVerifyTrust(&mut ctx, u32::MAX, action_id, data), 0);
            assert_eq!(crate::kernel32::last_error(), 0xdead_beef);
            assert_eq!(ctx.memory.read::<u32>(data.wrapping_add(WTD_STATE_DATA)), 0);

            // Second verify with NULL hwnd stores hWndParent == 0.
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_VERIFY);
            assert_eq!(
                WinVerifyTrustEx(&mut ctx, 0, action_id, data),
                TRUST_E_NOSIGNATURE
            );
            let hstate2 = ctx.memory.read::<u32>(data.wrapping_add(WTD_STATE_DATA));
            assert_ne!(hstate2, 0);
            let prov2 = WTHelperProvDataFromStateData(&mut ctx, hstate2);
            assert_eq!(
                ctx.memory.read::<u32>(prov2.wrapping_add(CPD_H_WND_PARENT)),
                0
            );
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_CLOSE);
            assert_eq!(WinVerifyTrust(&mut ctx, 0, action_id, data), 0);

            // WTD_STATEACTION_IGNORE leaves hWVTStateData cleared.
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_DATA), 0x1234_5678);
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_IGNORE);
            assert_eq!(
                WinVerifyTrust(&mut ctx, 0, action_id, data),
                TRUST_E_NOSIGNATURE
            );
            assert_eq!(ctx.memory.read::<u32>(data.wrapping_add(WTD_STATE_DATA)), 0);

            // L22: signed PE verified with WTD_STATEACTION_VERIFY populates a non-NULL signer and
            // certificate chain so WTHelperGetProvSignerFromChain / CertFromChain do not return NULL.
            let mut signed_pe = pe.clone();
            signed_pe[0xd8..0xdc].copy_from_slice(&0x180u32.to_le_bytes());
            signed_pe[0xdc..0xe0].copy_from_slice(&0x40u32.to_le_bytes());
            std::fs::write(dir.join("signed.exe"), &signed_pe).unwrap();
            let ws: Vec<u8> = "C:\\signed.exe"
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, path, &ws);
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_VERIFY);
            assert_eq!(WinVerifyTrust(&mut ctx, 0, action_id, data), ERROR_SUCCESS);
            let hstate_signed = ctx.memory.read::<u32>(data.wrapping_add(WTD_STATE_DATA));
            assert_ne!(hstate_signed, 0);
            let prov_signed = WTHelperProvDataFromStateData(&mut ctx, hstate_signed);
            let sgnr = WTHelperGetProvSignerFromChain(&mut ctx, prov_signed, 0, false, 0);
            assert_ne!(
                sgnr, 0,
                "trusted WTD_STATEACTION_VERIFY must provide a signer"
            );
            assert_eq!(ctx.memory.read::<u32>(sgnr), CRYPT_PROVIDER_SGNR_SIZE);
            let cert = WTHelperGetProvCertFromChain(&mut ctx, sgnr, 0);
            assert_ne!(cert, 0, "signer must provide a certificate entry");
            assert_eq!(ctx.memory.read::<u32>(cert), CRYPT_PROVIDER_CERT_SIZE);
            let cert_ctx = ctx.memory.read::<u32>(cert.wrapping_add(CPC_P_CERT));
            assert_ne!(cert_ctx, 0);
            assert_ne!(ctx.memory.read::<u32>(cert_ctx.wrapping_add(12)), 0);
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_CLOSE);
            assert_eq!(WinVerifyTrust(&mut ctx, 0, action_id, data), ERROR_SUCCESS);

            // L40: allocation failure returns ERROR_OUTOFMEMORY and leaves hWVTStateData untouched.
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x20);
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_DATA), 0xfeed_face);
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_VERIFY);
            assert_eq!(
                WinVerifyTrust(&mut ctx, 0, action_id, data),
                ERROR_OUTOFMEMORY
            );
            assert_eq!(crate::kernel32::last_error(), ERROR_OUTOFMEMORY);
            assert_eq!(
                ctx.memory.read::<u32>(data.wrapping_add(WTD_STATE_DATA)),
                0xfeed_face
            );

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

#[test]
fn helper_signer_and_cert_chain_bounds() {
    let mut ctx = crate::test_util::context();
    assert_eq!(WTHelperProvDataFromStateData(&mut ctx, 0), 0);
    assert_eq!(WTHelperGetProvCertFromChain(&mut ctx, 0, 0), 0);
    assert_eq!(WTHelperGetProvSignerFromChain(&mut ctx, 0, 0, false, 0), 0);

    let (prov, signers, counters, certs): (u32, u32, u32, u32) = (0x2000, 0x2200, 0x2400, 0x2600);
    ctx.memory
        .write::<u32>(prov.wrapping_add(CPD_CS_SIGNERS), 2);
    ctx.memory
        .write::<u32>(prov.wrapping_add(CPD_PAS_SIGNERS), signers);
    let sgnr1 = signers + CRYPT_PROVIDER_SGNR_SIZE;
    ctx.memory
        .write::<u32>(sgnr1.wrapping_add(CPS_CS_CERT_CHAIN), 3);
    ctx.memory
        .write::<u32>(sgnr1.wrapping_add(CPS_PAS_CERT_CHAIN), certs);
    ctx.memory
        .write::<u32>(sgnr1.wrapping_add(CPS_CS_COUNTER_SIGNERS), 1);
    ctx.memory
        .write::<u32>(sgnr1.wrapping_add(CPS_PAS_COUNTER_SIGNERS), counters);

    assert_eq!(
        WTHelperGetProvSignerFromChain(&mut ctx, prov, 0, false, 0),
        signers
    );
    assert_eq!(
        WTHelperGetProvSignerFromChain(&mut ctx, prov, 1, false, 0),
        sgnr1
    );
    assert_eq!(
        WTHelperGetProvSignerFromChain(&mut ctx, prov, 2, false, 0),
        0
    );
    assert_eq!(
        WTHelperGetProvSignerFromChain(&mut ctx, prov, 1, true, 0),
        counters
    );
    assert_eq!(
        WTHelperGetProvSignerFromChain(&mut ctx, prov, 1, true, 1),
        0
    );

    assert_eq!(WTHelperGetProvCertFromChain(&mut ctx, sgnr1, 0), certs);
    assert_eq!(
        WTHelperGetProvCertFromChain(&mut ctx, sgnr1, 2),
        certs + 2 * CRYPT_PROVIDER_CERT_SIZE
    );
    assert_eq!(WTHelperGetProvCertFromChain(&mut ctx, sgnr1, 3), 0);
}
