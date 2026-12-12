use log::info;
use rand::Rng;

use rs_matter::dm::clusters::app::on_off::{self, EffectVariantEnum, OnOffHooks};
use rs_matter::dm::clusters::decl::on_off as on_off_cluster;
use rs_matter::dm::{Cluster, Dataver};
use rs_matter::utils::cell::RefCell;
use rs_matter::utils::sync::blocking::Mutex;
use rs_matter::utils::sync::Signal;
use rs_matter::with;

use crate::BridgedHandler;

pub(crate) type LightOnOffHandler =
    on_off::OnOffHandler<'static, LightOnOffLogic, on_off::NoLevelControl>;

/// Creates an On/Off handler for the given bridged light endpoint.
///
/// `kv_key` is the persistence key of the endpoint's On/Off state.
pub(crate) fn create_light_handler(
    rand: &mut impl Rng,
    endpoint_id: u16,
    kv_key: u16,
) -> LightOnOffHandler {
    on_off::OnOffHandler::new_standalone(
        Dataver::new_rand(rand),
        endpoint_id,
        kv_key,
        LightOnOffLogic::new(endpoint_id),
    )
}

pub(crate) struct LightOnOffLogic {
    endpoint_id: u16,
    on_off: Mutex<RefCell<bool>>,
    auto_off_signal: Signal<Option<()>>,
}

impl LightOnOffLogic {
    /// Creates the device-specific On/Off logic for one endpoint.
    const fn new(endpoint_id: u16) -> Self {
        Self {
            endpoint_id,
            on_off: Mutex::new(RefCell::new(false)),
            auto_off_signal: Signal::new(None),
        }
    }

    /// Returns the last On/Off state applied to the light.
    #[allow(dead_code)]
    fn on_off(&self) -> bool {
        self.on_off.lock(|on_off| *on_off.borrow())
    }

    /// Resolves the configured human-readable name for this light.
    fn light_name(&self) -> &'static str {
        BridgedHandler::default_light_name(self.endpoint_id)
    }
}

impl OnOffHooks for LightOnOffLogic {
    /// Cluster metadata for the bridged On/Off light implementation.
    const CLUSTER: Cluster<'static> = on_off_cluster::FULL_CLUSTER
        .with_revision(6)
        .with_attrs(with!(
            required;
            on_off_cluster::AttributeId::OnOff
        ))
        .with_cmds(with!(
            on_off_cluster::CommandId::Off
                | on_off_cluster::CommandId::On
                | on_off_cluster::CommandId::Toggle
        ));

    /// Applies a new On/Off state to the light and emits log and auto-off signals.
    fn set_on_off(&self, on: bool) {
        self.on_off.lock(|on_off| *on_off.borrow_mut() = on);

        info!(
            "bulb_id={} bulb_name=\"{}\" on_off={}",
            self.endpoint_id,
            self.light_name(),
            on
        );

        if on {
            self.auto_off_signal.signal(());
        }
    }

    /// Ignores off-with-effect commands for this bridge-specific light logic.
    async fn handle_off_with_effect(&self, _effect: EffectVariantEnum) {}

    // INFO: enable this if you want to auto-off light after 1 second after its "on"
    // Waits for lights to turn on and emits an out-of-band off request after one second.
    // async fn run<F: Fn(OutOfBandMessage) + MaybeSend>(&self, notify: F) {
    //     loop {
    //         self.auto_off_signal.wait_signalled().await;
    //         Timer::after(Duration::from_secs(1)).await;
    //
    //         if self.on_off() {
    //             info!(
    //                 "bulb_id={} bulb_name=\"{}\" auto_off_after_s=1",
    //                 self.endpoint_id,
    //                 self.light_name()
    //             );
    //             notify(OutOfBandMessage::Off);
    //         }
    //     }
    // }
}
