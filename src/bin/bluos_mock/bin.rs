// Mock player compatible with BluOS
// Copyright (C) 2026 LimpSquid
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use blutui::discover::{AnnounceMessage, AnnounceRecord, DeviceClass, Packet};
use blutui::types::DeviceId;
use clap::Parser;
use tokio::signal::ctrl_c;
use tokio::time::sleep;
use tracing_subscriber::{EnvFilter, prelude::*};

mod device;

const LSDP_PORT: u16 = 11430;
const DEFAULT_ANNOUNCE_INTERVAL_SECS: u64 = 2;

#[derive(Parser, Debug)]
#[command(
    name = "bluos_mock",
    version,
    about = "Mock a BluOS device over LSDP for testing blutui",
    long_about = None
)]
struct Args {
    #[arg(short, long, default_value = "Mock Player")]
    name: String,
    #[arg(short, long, default_value = "P130")]
    model: String,
    #[arg(short, long, default_value = "1.0.0")]
    version: String,
    #[arg(short, long, default_value_t = 11000)]
    api_port: u16,
    #[arg(short, long, default_value_t = 12000)]
    web_port: u16,
    #[arg(long)]
    mac: Option<String>,
    #[arg(long)]
    ip: Option<IpAddr>,
    #[arg(long, default_value_t = Ipv4Addr::new(255, 255, 255, 255))]
    broadcast: Ipv4Addr,
    #[arg(long, default_value_t = DEFAULT_ANNOUNCE_INTERVAL_SECS)]
    announce_interval: u64,
}

fn resolve_node_id(mac: Option<&str>) -> anyhow::Result<Vec<u8>> {
    match mac {
        Some(mac) => {
            let parts: Vec<&str> = mac.split(':').collect();
            anyhow::ensure!(
                parts.len() == 6,
                "expected six colon-separated hex bytes, got '{mac}'"
            );
            parts
                .iter()
                .map(|byte| {
                    u8::from_str_radix(byte, 16).with_context(|| format!("invalid byte '{byte}'"))
                })
                .collect()
        }
        None => {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
                .to_le_bytes();

            let mut mac = [0u8; 6];
            mac.copy_from_slice(&nanos[..6]);
            mac[0] = (mac[0] & 0b1111_1100) | 0b0000_0010;
            Ok(mac.to_vec())
        }
    }
}

fn format_mac(node_id: &[u8]) -> String {
    node_id
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

fn announce_records(
    name: &str,
    model: &str,
    version: &str,
    api_port: u16,
    web_port: u16,
) -> Vec<AnnounceRecord> {
    let player = AnnounceRecord {
        class: DeviceClass::Player,
        fields: BTreeMap::from([
            ("name".to_string(), name.to_string()),
            ("port".to_string(), api_port.to_string()),
            ("__web_port".to_string(), web_port.to_string()),
            ("model".to_string(), model.to_string()),
            ("version".to_string(), version.to_string()),
        ]),
    };

    let testing = AnnounceRecord {
        class: DeviceClass::Testing,
        fields: BTreeMap::from([
            ("name".to_string(), name.to_string()),
            ("port".to_string(), api_port.to_string()),
            ("__web_port".to_string(), web_port.to_string()),
        ]),
    };

    vec![player, testing]
}

fn announce_packet(node_id: Vec<u8>, ip: IpAddr, records: Vec<AnnounceRecord>) -> Packet {
    Packet::new(AnnounceMessage {
        node_id,
        ip_addr: ip,
        records,
    })
}

fn bind_announce_socket() -> anyhow::Result<tokio::net::UdpSocket> {
    let sock = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None)?;
    sock.set_broadcast(true)?;
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0).into())?;

    Ok(tokio::net::UdpSocket::from_std(sock.into())?)
}

fn detect_local_ip() -> IpAddr {
    UdpSocket::bind(("0.0.0.0", 0))
        .ok()
        .and_then(|sock| {
            sock.connect(("8.8.8.8", 80)).ok()?;
            sock.local_addr().ok()
        })
        .map(|addr| addr.ip())
        .unwrap_or_else(|| IpAddr::V4(Ipv4Addr::LOCALHOST))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::registry()
        .with(EnvFilter::from_default_env())
        .with(
            tracing_subscriber::fmt::layer()
                .with_thread_ids(false)
                .with_file(false)
                .with_line_number(false),
        )
        .init();
    let args = Args::parse();
    let node_id = resolve_node_id(args.mac.as_deref())?;
    let device_id = DeviceId::new(&node_id);
    let device_ip = args.ip.unwrap_or_else(detect_local_ip);
    let announce_records = announce_records(
        &args.name,
        &args.model,
        &args.version,
        args.api_port,
        args.web_port,
    );
    let broadcast_addr = SocketAddr::V4(SocketAddrV4::new(args.broadcast, LSDP_PORT));
    let socket = Arc::new(bind_announce_socket()?);

    tracing::info!(
        %device_id,
        name = %args.name,
        model = %args.model,
        version = %args.version,
        api_port = %args.api_port,
        web_port = %args.web_port,
        "advertising device"
    );

    let device = device::Device::new(
        args.name.clone(),
        args.model.clone(),
        args.version.clone(),
        format_mac(&node_id),
        device_ip,
        args.api_port,
        args.web_port,
    );

    tokio::spawn(async move {
        if let Err(error) = device.run().await {
            tracing::error!(?error, "device failure");
        }
    });

    let announce_packet = announce_packet(node_id, device_ip, announce_records).encode()?;
    let announce_interval = Duration::from_secs(args.announce_interval);

    tokio::spawn(async move {
        tracing::info!(
            "announcing every {announce_interval:?} to {broadcast_addr} on port {LSDP_PORT}"
        );

        loop {
            if let Err(error) = socket.send_to(&announce_packet, broadcast_addr).await {
                tracing::error!(?error, "announce failure");
            }

            sleep(announce_interval).await;
        }
    });

    ctrl_c().await?;
    tracing::info!("terminating");

    Ok(())
}
