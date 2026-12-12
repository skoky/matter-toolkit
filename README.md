# Matter Example in Rust

This repository contains two example applications written in Rust. The `bridge` app demonstrates a CSA Matter bridge application with 1 or 2 connected lights. The `client` app demonstrates a CSA Matter client application. The bridge app can be paired or commissioned with any Matter-certified controller (or client), such as Alexa or Siri. Please review the documentation for those controllers before commissioning, as they might require an additional hardware component, like a HomePod, to work.

By default, commissioning works for devices already connected to the same network (Ethernet or Wi-Fi). With the optional `ble` Cargo feature, the bridge can be commissioned over Bluetooth LE and given Wi-Fi credentials by the commissioner, and `clientui` can commission such a device. See [BLE commissioning with Wi-Fi provisioning](#ble-commissioning-with-wi-fi-provisioning).

For terminology and more information, see the [CSA's Matter website](https://csa-iot.org/all-solutions/matter/). The code uses a Rust-based implementation of the protocol, utilizing the crate `rs-matter` for the bridge and `matc` for the client.

Both the bridge and client have only been tested on Ubuntu Linux (x86-64) and Raspberry Pi (arm64). The OS is important here because of the implementation of mDNS, which Matter uses for broadcasting commissionable devices. The bridge uses the built-in mDNS responder of the `rs-matter` stack, which picks the network interface automatically (it prefers an interface with both IPv4 and link-local IPv6 addresses). The `rs-matter` crate has other mDNS implementations (Avahi, systemd-resolved, zeroconf) that can be swapped in for other operating systems.

The CSA requires production devices to be certified. This example is, of course, not certified. When commissioning—i.e., pairing with standard products like Siri or Alexa—they will warn you about the missing certification. This is just a formality, and you can continue the commissioning process.

## Supported Matter version

Both apps target **Matter 1.6**:

* `bridge`: `rs-matter` 0.5.1 reports Matter specification version 1.6.0.0 and Data Model revision 21, and its clusters and device types are generated from the Matter 1.6 data model.
* `client`: `matc` (commit `c73cda0`) generates its cluster codecs from the Matter 1.6 data model XML.

# Bridge Example

The bridge starts in a so-called "commissionable" mode if the `.matter_kvs` directory is not present in the current directory. The directory will then be created, and security keys will be stored inside it. By default, the commissioning window remains open for 15 minutes. This is set by the `MAX_COMM_WINDOW_TIMEOUT_SECS` constant from the `rs-matter` crate and can be customized. Once the bridge is commissioned successfully, it will start in commissioned mode after a restart. To clear the commission state, simply delete the `.matter_kvs` directory.

The bridge can also include custom logic. For example, a light can be configured to turn off automatically after a certain amount of time. See the code in `light_on_off.rs` to customize this logic. There is commented-out code that automatically switches the light off 1 second after it is turned on via the Matter interface.

Additionally, the bridge does not have to offer 2 lights for commissioning. Check the usage of the `SECOND_LIGHT_ENABLED` environment variable in `lib.rs` to configure whether one or two lights are presented to the commissioning party.

The bridge is built on `rs-matter`'s `MatterStack`, which runs transport, mDNS and the data model as a single future. The bridge awaits that future inside Tokio, but any executor works; the `rs-matter` examples use a plain `block_on`, and Embassy is recommended for smaller devices.

**Known issues:**
* Once the bridge is commissioned and restarted, the first command fails with an unknown session error. The second and subsequent commands seem to work correctly.
* Some errors appear in the log indicating that certain features are not yet implemented. This is likely due to incomplete implementations that do not fully follow the Matter specification.

# Client Examples

The `client` crate uses `matc`, a separate Matter controller/client implementation. It currently builds two client binaries:

* `clientui`: an interactive terminal UI for scanning, commissioning, naming endpoints, managing commissioned devices, and invoking endpoint commands.
* `invoker`: a small command-line client for invoking one command on a saved device endpoint.

Both clients use the same local state file, `client/client-state.toml`. The terminal UI writes this file when devices are commissioned or endpoint aliases are renamed. The invoker reads it to resolve a device name and endpoint name to the saved node ID, address, and endpoint ID.

Run the terminal UI from the `client` directory:

```sh
cargo run --bin clientui
```

In the terminal UI, use `r` to scan, `c` to commission a selected commissionable device, and `m` or Enter to manage a saved commissioned device. The manage screen supports On/Off endpoints, Actions-cluster entries, endpoint alias changes, fabric label updates, and decommissioning.

Run the invoker from the `client` directory:

```sh
cargo run --bin invoker -- "<device name>" "<endpoint name>" "<action>"
```

# BLE commissioning with Wi-Fi provisioning

Both apps have an optional `ble` Cargo feature. With it, the bridge does not need to be on a network before commissioning: it advertises over Bluetooth LE, the commissioner (a phone app or `clientui`) connects over BLE, commissions it and sends it the Wi-Fi network name and password, and the bridge then joins that Wi-Fi network and continues over Wi-Fi.

Build requirements: `clientui` with the `ble` feature needs the `libdbus-1-dev` and `pkg-config` packages. The bridge needs no extra packages.

## Bridge

Run the bridge with the `ble` feature on the device that should join Wi-Fi:

```sh
cd bridge
WIFI_INTERFACE=wlan0 cargo run --features ble
```

`WIFI_INTERFACE` is the Wi-Fi interface NetworkManager should connect (default `wlan0`; see `nmcli device`). `SECOND_LIGHT_ENABLED` works as before. When the bridge is not commissioned it prints a QR code that advertises BLE, and the pairing code is saved to `pairing_code.txt` as before. Scan the QR code or enter the pairing code in the phone app.

## Client

Build `clientui` with the `ble` feature and press `w` on the overview screen:

```sh
cd client
cargo run --features ble --bin clientui
```

`clientui` asks for the device's manual pairing code or `MT:` QR payload, the Wi-Fi network name and the Wi-Fi password, then scans for the device over BLE (up to 30 seconds), commissions it, provisions the Wi-Fi credentials, finds the device on the network over mDNS and completes commissioning over IP. After that, the device is named and saved like any other commissioned device, and `invoker` can control it.

## Limitations

* Linux only, with BlueZ (`bluetoothd`) for Bluetooth and NetworkManager for Wi-Fi. `wpa_supplicant` without NetworkManager, macOS and Windows are not supported by these apps.
* Wi-Fi only: Thread provisioning is not implemented.
* The bridge uses one Wi-Fi interface (`WIFI_INTERFACE`) and the default Bluetooth adapter, and `clientui` uses the first Bluetooth adapter. NetworkManager creates and activates a Wi-Fi connection for the provisioned network on that interface, which changes the host's networking. This is meant for a dedicated device such as a Raspberry Pi, not for a workstation. The user running the bridge needs permission to manage NetworkManager connections (polkit) and to register Bluetooth services and advertisements with BlueZ.
* The bridge uses BLE only while its commissioning window is open (15 minutes after start when not commissioned). It does not run BLE and Wi-Fi at the same time: once provisioned, it continues over Wi-Fi only. To commission it over BLE again, delete `.matter_kvs` and restart it.
* With the `ble` feature, the bridge is a Wi-Fi device and is commissioned over BLE only, not over Ethernet or an already connected network. Build it without the feature for that.
* `clientui` cannot commission over BLE with an 8-digit passcode alone: BLE scanning needs the discriminator from the manual pairing code or QR payload. A manual pairing code only carries a short (4-bit) discriminator, so if several uncommissioned devices with the same short discriminator are in range, `clientui` connects to the first one found. Use the QR payload to avoid that.
* After the BLE phase, the machine running `clientui` has to reach the device on the provisioned Wi-Fi network (same LAN, mDNS not blocked), because commissioning completes over IP.
* The Wi-Fi password is sent to the device over the encrypted commissioning session and is not stored by `clientui`. `clientui` cannot change the Wi-Fi network of an already commissioned device; to move the bridge to another Wi-Fi network, delete `.matter_kvs` and commission it again.
* The bridge still uses the test device attestation certificates and the test passcode, so phone apps warn about an uncertified device.
* Tested on Ubuntu so far: the bridge starts and advertises over BLE, and `clientui`'s BLE scan runs. A full BLE commissioning (phone or `clientui` provisioning Wi-Fi to a separate device) has not been tested yet.
