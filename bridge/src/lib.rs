#![recursion_limit = "256"]

use core::pin::pin;

use rand::Rng;

use rs_matter::crypto::{Crypto, default_crypto};
use rs_matter::dm::clusters::app::on_off::{self, OnOffHooks as _};
use rs_matter::dm::clusters::desc::{self, ClusterHandler as _};
use rs_matter::dm::clusters::groups::{self, ClusterHandler as _};
use rs_matter::dm::devices::test::{DAC_PRIVKEY, TEST_DEV_ATT, TEST_DEV_COMM, TEST_DEV_DET};
use rs_matter::dm::devices::{
    DEV_TYPE_AGGREGATOR, DEV_TYPE_BRIDGED_NODE, DEV_TYPE_ON_OFF_LIGHT, DEV_TYPE_ROOT_NODE,
};
use rs_matter::dm::endpoints::ROOT_ENDPOINT_ID;
use rs_matter::dm::networks::SysNetifs;
use rs_matter::dm::{
    Access, Async, Attribute, Cluster, DataModel, Dataver, DeviceType, EmptyHandler, Endpoint, Handler,
    InvokeContext, MatchContext, Node, NonBlockingHandler, Quality, ReadContext, ReadReply, Reply,
    WriteContext,
};
use rs_matter::error::{Error, ErrorCode};
use rs_matter::persist::{DirKvBlobStore, KvBlobStoreAccess, VENDOR_KEYS_START};
use rs_matter::stack::MatterStack;
use rs_matter::stack::net::std::StdNetStack;
use rs_matter::tlv::{TLVBuilderParent, Utf8StrBuilder};
use rs_matter::transport::network::mdns::builtin::BuiltinMdns;
use rs_matter::utils::init::InitMaybeUninit;
use rs_matter::{Matter, clusters, devices, with};

pub use rs_matter::dm::clusters::decl::bridged_device_basic_information::{
    self, ClusterHandler as _, KeepActiveRequest,
};

use static_cell::StaticCell;

mod light_on_off;

use light_on_off::{LightOnOffHandler, LightOnOffLogic, create_light_handler};

/// Fallback name used for bridged endpoints without a specific label.
const DEFAULT_LIGHT_NAME: &str = "Example Light Bridge";
/// Matter cluster identifier for OTA Software Update Requestor.
const OTA_REQUESTOR_CLUSTER_ID: u32 = 0x002A;
/// Attribute identifier for the default OTA provider list.
const OTA_REQUESTOR_DEFAULT_PROVIDERS_ATTR_ID: u32 = 0;

/// The network the bridge is on: Ethernet (or an already connected Wi-Fi) by default.
#[cfg(not(feature = "ble"))]
type Network = rs_matter::dm::networks::eth::EthNetwork<'static>;
/// The network the bridge is on: Wi-Fi provisioned over BLE with the `ble` feature.
#[cfg(feature = "ble")]
type Network = rs_matter::dm::networks::wireless::WifiNetworks;

/// The bump allocator size of the Matter stack, in bytes.
#[cfg(not(feature = "ble"))]
const BUMP_SIZE: usize = 32 * 1024;
/// The bump allocator size of the Matter stack, in bytes.
#[cfg(feature = "ble")]
const BUMP_SIZE: usize = 64 * 1024;

/// Wi-Fi interface used when `WIFI_INTERFACE` is not set.
#[cfg(feature = "ble")]
const DEFAULT_WIFI_INTERFACE: &str = "wlan0";

/// The stack is allocated statically to avoid program stack blowups.
static MATTER_STACK: StaticCell<MatterStack<BUMP_SIZE, Network>> = StaticCell::new();

/// Starts the bridge inside the current Tokio runtime.
pub async fn run_bridge() -> Result<(), Error> {
    let stack = MATTER_STACK.uninit().init_with(MatterStack::init(
        &TEST_DEV_DET,
        TEST_DEV_COMM,
        &TEST_DEV_ATT,
    ));

    let mut store = DirKvBlobStore::new(std::env::current_dir()?.join(".matter_kvs"));

    let crypto = default_crypto(rand::rng(), DAC_PRIVKEY);
    let mut rand = crypto.rand()?;

    stack.startup(&crypto, &mut store).await?;

    if !stack.matter().has_fabrics() {
        save_pairing_files(stack.matter());
    }

    let kv = stack.kv(store);

    let second_light_enabled = second_light_enabled();
    let node = if second_light_enabled {
        log::info!("Second light enabled");
        NODE_TWO_LIGHTS
    } else {
        NODE_SINGLE_LIGHT
    };

    let on_off_handler_ep2 = create_light_handler(&mut rand, 2, VENDOR_KEYS_START + 0x10);
    let on_off_handler_ep3 = create_light_handler(&mut rand, 3, VENDOR_KEYS_START + 0x11);

    let handler = data_model(
        stack.matter(),
        node,
        rand,
        &on_off_handler_ep2,
        &on_off_handler_ep3,
    );

    run_stack(stack, &crypto, handler, kv).await
}

/// Runs the stack on the already configured host network.
#[cfg(not(feature = "ble"))]
async fn run_stack(
    stack: &MatterStack<'_, BUMP_SIZE, Network>,
    crypto: impl Crypto,
    handler: impl DataModel,
    kv: impl KvBlobStoreAccess,
) -> Result<(), Error> {
    use rs_matter::stack::eth::PreexistingEthernet;

    let matter = pin!(stack.run_eth(
        PreexistingEthernet::new(StdNetStack::new(), SysNetifs, &(), BuiltinMdns::new()),
        crypto,
        handler,
        kv,
        (),
    ));

    matter.await
}

/// Runs the stack with BLE commissioning (BlueZ) and Wi-Fi provisioning (NetworkManager).
///
/// BLE is only used while the bridge is not connected to Wi-Fi; once a commissioner
/// has provisioned the Wi-Fi credentials, the bridge continues over Wi-Fi only.
#[cfg(feature = "ble")]
async fn run_stack(
    stack: &MatterStack<'_, BUMP_SIZE, Network>,
    crypto: impl Crypto,
    handler: impl DataModel,
    kv: impl KvBlobStoreAccess,
) -> Result<(), Error> {
    use rs_matter::dm::networks::wifi::nm::NetMgrCtl;
    use rs_matter::stack::ble::BluezGattPeripheral;
    use rs_matter::stack::wireless::PreexistingWireless;
    use rs_matter::utils::zbus::Connection;

    let wifi_interface =
        std::env::var("WIFI_INTERFACE").unwrap_or_else(|_| DEFAULT_WIFI_INTERFACE.to_string());
    log::info!("BLE commissioning enabled, Wi-Fi interface {wifi_interface} managed by NetworkManager");

    let connection = Connection::system().await?;

    let matter = pin!(stack.run_wifi_no_coex(
        PreexistingWireless::new(
            StdNetStack::new(),
            SysNetifs,
            NetMgrCtl::new(&connection, &wifi_interface),
            BuiltinMdns::new(),
            BluezGattPeripheral::new(&connection, None),
        ),
        crypto,
        handler,
        kv,
        (),
    ));

    matter.await
}

fn save_pairing_files(matter: &Matter) {
    let Some(comm_data) = matter.dev_comm().passcode() else {
        return;
    };
    let pairing_code = comm_data.compute_pretty_pairing_code();
    // https://project-chip.github.io/connectedhomeip/qrcode.html?data=MT%3A-24J042C000GM363000

    // let payload = match standard_qr_payload(matter, disc_caps) {
    //     Ok(p) => p,
    //     Err(e) => {
    //         log::error!("Failed to get QR payload: {:?}", e);
    //         return;
    //     }
    // };
    //
    // let mut buf = vec![0u8; 2048];
    // let (qr_text, _) = match payload.as_str(&mut buf) {
    //     Ok(r) => r,
    //     Err(e) => {
    //         log::error!("Failed to encode QR text: {:?}", e);
    //         return;
    //     }
    // };
    // let qr_text_owned = qr_text.to_string();

    // let content = format!("Pairing Code: {}\nQR Code URL: https://project-chip.github.io/connectedhomeip/qrcode.html?data={}\n", pairing_code, qr_text_owned);
    let content = format!("Pairing Code: {}", pairing_code);
    if let Err(e) = std::fs::write("pairing_code.txt", &content) {
        log::error!("Failed to save pairing_code.txt: {}", e);
    } else {
        log::info!("Pairing code saved to pairing_code.txt");
    }

    // let mut qr_buf = vec![0u8; 8192];
    // let mid = qr_buf.len() / 2;
    // let (tmp_buf, out_buf) = qr_buf.split_at_mut(mid);
    // let qr = match Qr::compute(&qr_text_owned, tmp_buf, out_buf) {
    //     Ok(q) => q,
    //     Err(e) => {
    //         log::error!("Failed to compute QR code: {:?}", e);
    //         return;
    //     }
    // };
    //
    // let size = qr.size();
    // let scale = 10u32;
    // let border = 4u32;
    // let img_size = (size + 2 * border) * scale;
    // let mut img = image::GrayImage::new(img_size, img_size);
    //
    // for py in 0..img_size {
    //     for px in 0..img_size {
    //         let mx = (px / scale) as i32 - border as i32;
    //         let my = (py / scale) as i32 - border as i32;
    //         let is_dark = mx >= 0
    //             && my >= 0
    //             && mx < size as i32
    //             && my < size as i32
    //             && qr.get_module(mx, my);
    //         img.put_pixel(px, py, image::Luma([if is_dark { 0u8 } else { 255u8 }]));
    //     }
    // }

    // if let Err(e) = img.save("pairing_qr.png") {
    //     log::error!("Failed to save pairing_qr.png: {}", e);
    // } else {
    //     log::info!("QR code image saved to pairing_qr.png");
    // }
}

fn second_light_enabled() -> bool {
    matches!(
        std::env::var("SECOND_LIGHT_ENABLED").as_deref(),
        Ok("true") | Ok("TRUE") | Ok("True")
    )
}

/// Static node metadata for the full bridge topology.
const NODE_TWO_LIGHTS: Node<'static> = Node {
    endpoints: &[
        ROOT_ENDPOINT,
        AGGREGATOR_ENDPOINT,
        light_endpoint(2),
        light_endpoint(3),
    ],
};

/// Static node metadata for the single-light bridge topology.
const NODE_SINGLE_LIGHT: Node<'static> = Node {
    endpoints: &[ROOT_ENDPOINT, AGGREGATOR_ENDPOINT, light_endpoint(2)],
};

#[cfg(not(feature = "ble"))]
const ROOT_ENDPOINT: Endpoint<'static> = Endpoint::new(
    ROOT_ENDPOINT_ID,
    devices!(DEV_TYPE_ROOT_NODE),
    clusters!(eth; OtaRequestorHandler::CLUSTER),
);

#[cfg(feature = "ble")]
const ROOT_ENDPOINT: Endpoint<'static> = Endpoint::new(
    ROOT_ENDPOINT_ID,
    devices!(DEV_TYPE_ROOT_NODE),
    clusters!(wifi; OtaRequestorHandler::CLUSTER),
);

const AGGREGATOR_ENDPOINT: Endpoint<'static> = Endpoint::new(
    1,
    devices!(DEV_TYPE_AGGREGATOR),
    clusters!(desc::DescHandler::CLUSTER),
);

const LIGHT_DEVICE_TYPES: &[DeviceType] = devices!(DEV_TYPE_ON_OFF_LIGHT, DEV_TYPE_BRIDGED_NODE);

const LIGHT_CLUSTERS: &[Cluster<'static>] = clusters!(
    desc::DescHandler::CLUSTER,
    groups::GroupsHandler::CLUSTER,
    BridgedHandler::CLUSTER,
    LightOnOffLogic::CLUSTER
);

const fn light_endpoint(id: u16) -> Endpoint<'static> {
    Endpoint::new(id, LIGHT_DEVICE_TYPES, LIGHT_CLUSTERS)
}

/// Builds the data model handler chain for the bridge.
///
/// Handlers for endpoint 3 are always present; they are only reachable when `node`
/// declares that endpoint.
fn data_model<'a>(
    matter: &'a Matter<'a>,
    node: Node<'static>,
    mut rand: impl Rng + Copy,
    on_off_ep2: &'a LightOnOffHandler,
    on_off_ep3: &'a LightOnOffHandler,
) -> impl DataModel + 'a {
    (
        node,
        EmptyHandler
            .chain(
                |e, c| e == ROOT_ENDPOINT_ID && c != OTA_REQUESTOR_CLUSTER_ID,
                Async(MatterStack::<0, Network>::root_handler(
                    matter,
                    &(),
                    rand,
                )),
            )
            .chain(
                |e, c| e == ROOT_ENDPOINT_ID && c == OTA_REQUESTOR_CLUSTER_ID,
                Async(OtaRequestorHandler::new(Dataver::new_rand(&mut rand))),
            )
            .chain(
                |e, c| e == 1 && c == desc::DescHandler::CLUSTER.id,
                Async(desc::DescHandler::new_aggregator(Dataver::new_rand(&mut rand)).adapt()),
            )
            .chain(
                |e, c| e == 2 && c == desc::DescHandler::CLUSTER.id,
                Async(desc::DescHandler::new(Dataver::new_rand(&mut rand)).adapt()),
            )
            .chain(
                |e, c| e == 2 && c == groups::GroupsHandler::CLUSTER.id,
                Async(groups::GroupsHandler::new(Dataver::new_rand(&mut rand), matter).adapt()),
            )
            .chain(
                |e, c| e == 2 && c == LightOnOffLogic::CLUSTER.id,
                Async(on_off::HandlerAdaptor(on_off_ep2)),
            )
            .chain(
                |e, c| e == 2 && c == BridgedHandler::CLUSTER.id,
                Async(BridgedHandler::new(Dataver::new_rand(&mut rand)).adapt()),
            )
            .chain(
                |e, c| e == 3 && c == desc::DescHandler::CLUSTER.id,
                Async(desc::DescHandler::new(Dataver::new_rand(&mut rand)).adapt()),
            )
            .chain(
                |e, c| e == 3 && c == groups::GroupsHandler::CLUSTER.id,
                Async(groups::GroupsHandler::new(Dataver::new_rand(&mut rand), matter).adapt()),
            )
            .chain(
                |e, c| e == 3 && c == LightOnOffLogic::CLUSTER.id,
                Async(on_off::HandlerAdaptor(on_off_ep3)),
            )
            .chain(
                |e, c| e == 3 && c == BridgedHandler::CLUSTER.id,
                Async(BridgedHandler::new(Dataver::new_rand(&mut rand)).adapt()),
            ),
    )
}

#[derive(Clone, Debug)]
pub struct BridgedHandler {
    dataver: Dataver,
}

impl BridgedHandler {
    /// Creates a bridged device information handler.
    pub const fn new(dataver: Dataver) -> Self {
        Self { dataver }
    }

    /// Adapts this handler to the generated cluster adaptor type.
    pub const fn adapt(self) -> bridged_device_basic_information::HandlerAdaptor<Self> {
        bridged_device_basic_information::HandlerAdaptor(self)
    }

    /// Returns the configured display name for a bridged endpoint.
    pub(crate) fn default_light_name(endpoint_id: u16) -> &'static str {
        match endpoint_id {
            2 => "Light 1",
            3 => "Light 2",
            _ => DEFAULT_LIGHT_NAME,
        }
    }

    /// Returns the stable unique identifier for a bridged endpoint.
    fn default_light_unique_id(endpoint_id: u16) -> &'static str {
        match endpoint_id {
            2 => "light-1",
            3 => "light-2",
            _ => "pnp-bridge-light",
        }
    }
}

impl bridged_device_basic_information::ClusterHandler for BridgedHandler {
    /// Cluster metadata for Bridged Device Basic Information.
    const CLUSTER: Cluster<'static> = bridged_device_basic_information::FULL_CLUSTER
        .with_features(0)
        .with_attrs(with!(
            required;
            bridged_device_basic_information::AttributeId::ProductName
                | bridged_device_basic_information::AttributeId::NodeLabel
                | bridged_device_basic_information::AttributeId::UniqueID
        ))
        .with_cmds(with!());

    /// Returns the current data version.
    fn dataver(&self) -> u32 {
        self.dataver.get()
    }

    /// Marks the data version as changed.
    fn dataver_changed(&self) {
        self.dataver.changed();
    }

    /// Returns the product name for the bridged endpoint.
    fn product_name<P: TLVBuilderParent>(
        &self,
        ctx: impl ReadContext,
        builder: Utf8StrBuilder<P>,
    ) -> Result<P, Error> {
        Ok(builder.set(Self::default_light_name(
            ctx.endpt().unwrap_or_default(),
        ))?)
    }

    /// Returns the node label for the bridged endpoint.
    fn node_label<P: TLVBuilderParent>(
        &self,
        ctx: impl ReadContext,
        builder: Utf8StrBuilder<P>,
    ) -> Result<P, Error> {
        Ok(builder.set(Self::default_light_name(
            ctx.endpt().unwrap_or_default(),
        ))?)
    }

    /// Reports the bridged endpoint as reachable.
    fn reachable(&self, _ctx: impl ReadContext) -> Result<bool, Error> {
        Ok(true)
    }

    /// Returns the unique identifier for the bridged endpoint.
    fn unique_id<P: TLVBuilderParent>(
        &self,
        ctx: impl ReadContext,
        builder: Utf8StrBuilder<P>,
    ) -> Result<P, Error> {
        Ok(builder.set(Self::default_light_unique_id(
            ctx.endpt().unwrap_or_default(),
        ))?)
    }

    /// Accepts keep-active requests without additional handling.
    fn handle_keep_active(
        &self,
        _ctx: impl InvokeContext,
        _request: KeepActiveRequest<'_>,
    ) -> Result<(), Error> {
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct OtaRequestorHandler {
    dataver: Dataver,
}

impl OtaRequestorHandler {
    /// Cluster metadata for the minimal OTA Requestor implementation.
    const CLUSTER: Cluster<'static> = Cluster::new(
        OTA_REQUESTOR_CLUSTER_ID,
        1,
        0,
        rs_matter::attributes!(Attribute::new(
            OTA_REQUESTOR_DEFAULT_PROVIDERS_ATTR_ID,
            Access::RWVA,
            Quality::A,
        )),
        &[],
        &[],
        with!(all),
        with!(),
        with!(),
    );

    /// Creates the OTA Requestor handler.
    const fn new(dataver: Dataver) -> Self {
        Self { dataver }
    }
}

impl Handler for OtaRequestorHandler {
    /// Marks the data version as changed.
    fn bump_dataver(&self, _ctx: impl MatchContext) {
        self.dataver.changed();
    }

    /// Serves OTA Requestor attribute reads.
    fn read(&self, ctx: impl ReadContext, reply: impl ReadReply) -> Result<(), Error> {
        let attr = ctx.attr();

        if attr.is_system() {
            if let Some(writer) = reply.with_dataver(self.dataver.get())? {
                return attr.cluster(ctx.metadata(), |cluster| cluster.read(attr, writer));
            }

            return Ok(());
        }

        match attr.attr_id {
            OTA_REQUESTOR_DEFAULT_PROVIDERS_ATTR_ID => {
                let Some(writer) = reply.with_dataver(self.dataver.get())? else {
                    return Ok(());
                };

                let empty: &[u8] = &[];
                writer.set(empty)
            }
            _ => Err(ErrorCode::AttributeNotFound.into()),
        }
    }

    /// Accepts writes to the default OTA provider list.
    fn write(&self, ctx: impl WriteContext) -> Result<(), Error> {
        match ctx.attr().attr_id {
            OTA_REQUESTOR_DEFAULT_PROVIDERS_ATTR_ID => {
                self.dataver.changed();
                Ok(())
            }
            _ => Err(ErrorCode::AttributeNotFound.into()),
        }
    }
}

impl NonBlockingHandler for OtaRequestorHandler {}
