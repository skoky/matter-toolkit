use rs_matter::Matter;
use rs_matter::pairing::DiscoveryCapabilities;
use rs_matter::pairing::qr::{CommFlowType, NoOptionalData, Qr, QrPayload, QrTextType, no_optional_data};

pub fn save_pairing_files(matter: &Matter, disc_caps: DiscoveryCapabilities) {
    let pairing_code = matter.dev_comm().compute_pretty_pairing_code();

    // Get QR text (e.g. MT:-24J042C000GM363000)
    let payload: QrPayload<'_, NoOptionalData> = QrPayload::new_from_basic_info(
        disc_caps,
        CommFlowType::Standard,
        matter.dev_comm().clone(),
        matter.dev_det(),
        no_optional_data as _,
    );
    let mut text_buf = vec![0u8; 256];
    let qr_text = match payload.as_str(&mut text_buf) {
        Ok((t, _)) => t.to_string(),
        Err(e) => {
            log::error!("Failed to encode QR text: {:?}", e);
            return;
        }
    };

    let content = format!(
        "Pairing Code: {}\nQR Code: {}\nQR Code URL: https://project-chip.github.io/connectedhomeip/qrcode.html?data={}\n",
        pairing_code, qr_text, qr_text
    );
    if let Err(e) = std::fs::write("pairing_code.txt", &content) {
        log::error!("Failed to save pairing_code.txt: {}", e);
    } else {
        log::info!("Pairing code saved to pairing_code.txt");
    }

    // Render and save QR code as Unicode text
    let mut tmp_buf = vec![0u8; 4096];
    let mut out_buf = vec![0u8; 8192];
    let qr = match Qr::compute(&qr_text, &mut tmp_buf, &mut out_buf) {
        Ok(q) => q,
        Err(e) => {
            log::error!("Failed to compute QR code: {:?}", e);
            return;
        }
    };
    let mut render_buf = vec![0u8; 8192];
    let qr_str = match qr.as_str(QrTextType::Unicode, 4, false, &mut render_buf) {
        Ok((s, _)) => s.to_string(),
        Err(e) => {
            log::error!("Failed to render QR code: {:?}", e);
            return;
        }
    };
    if let Err(e) = std::fs::write("pairing_qr.txt", &qr_str) {
        log::error!("Failed to save pairing_qr.txt: {}", e);
    } else {
        log::info!("QR code saved to pairing_qr.txt");
    }

    // Render and save QR code as PNG image
    const SCALE: u32 = 10;
    const BORDER: u32 = 4;
    let size = qr.size() as u32;
    let img_size = (size + 2 * BORDER) * SCALE;
    let mut img = image::GrayImage::new(img_size, img_size);
    for py in 0..img_size {
        for px in 0..img_size {
            let mx = (px / SCALE) as i32 - BORDER as i32;
            let my = (py / SCALE) as i32 - BORDER as i32;
            let is_dark = mx >= 0
                && my >= 0
                && mx < size as i32
                && my < size as i32
                && qr.get_module(mx, my);
            img.put_pixel(px, py, image::Luma([if is_dark { 0u8 } else { 255u8 }]));
        }
    }
    if let Err(e) = img.save("pairing_qr.png") {
        log::error!("Failed to save pairing_qr.png: {}", e);
    } else {
        log::info!("QR code image saved to pairing_qr.png");
    }
}
