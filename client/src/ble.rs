use std::sync::Arc;

use anyhow::{Context, Result};
use matc::certmanager::{self, CertManager};
use matc::{controller, transport};

use crate::matter::{
    detect_device_label, ensure_credentials, load_endpoints, CERT_PATH, DEFAULT_LOCAL_ADDRESS,
};
use crate::network;
use crate::setup_code;
use crate::state::AppState;
use crate::types::PendingCommission;

/// Commissions a device over BLE and provisions it with the given Wi-Fi credentials.
///
/// After the BLE phase the device joins Wi-Fi; commissioning completes over the IP network,
/// so this host must reach the device's Wi-Fi network.
pub async fn start_commission_ble(
    state: &AppState,
    setup_code: &str,
    ssid: &str,
    password: &str,
) -> Result<PendingCommission> {
    ensure_credentials(state)?;

    let info = setup_code::parse_ble_setup_code(setup_code)?;
    let cm: Arc<dyn CertManager> = certmanager::FileCertManager::load(CERT_PATH)?;
    let transport = transport::Transport::new(DEFAULT_LOCAL_ADDRESS).await?;
    let controller = controller::Controller::new(&cm, &transport, cm.get_fabric_id())?;
    let mdns = matc::mdns2::MdnsService::new().await?;
    let node_id = state.next_node_id();

    let mut connection = controller
        .commission_ble(
            info.discriminator,
            info.is_short_discriminator,
            info.passcode,
            node_id,
            state.controller_id,
            matc::NetworkCreds::WiFi {
                ssid: ssid.as_bytes().to_vec(),
                creds: password.as_bytes().to_vec(),
            },
            &mdns,
        )
        .await
        .context("BLE commissioning")?;

    let address =
        network::find_operational_address(node_id, std::time::Duration::from_secs(5))?
            .unwrap_or_default();
    let detected_label = detect_device_label(&mut connection, 0)
        .await
        .unwrap_or_else(|| format!("BLE device {node_id}"));
    let endpoints = load_endpoints(&mut connection).await.unwrap_or_default();

    Ok(PendingCommission {
        connection,
        node_id,
        address,
        device_label: detected_label,
        fabric_label: state.fabric_label.clone(),
        endpoints,
    })
}
