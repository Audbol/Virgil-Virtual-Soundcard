use crate::common::*;
use crate::device_server::flows_tx::FlowInfo;
use itertools::Itertools;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tokio::sync::Mutex;

use super::flows_tx::{FlowsTransmitter, FPP_MAX, MAX_FLOWS};
use crate::protocol::flows_control::{FlowControlError, FlowHandle};
const HEADER_LEN: usize = req_resp::HEADER_LENGTH;

use crate::{
  byte_utils::{make_u16, read_0term_str_from_buffer},
  device_info::DeviceInfo,
  net_utils::UdpSocketWrapper,
  protocol::req_resp,
};
use tokio::sync::broadcast::Receiver as BroadcastReceiver;

pub async fn run_server(
  self_info: Arc<DeviceInfo>,
  flows_tx: Arc<Mutex<Option<FlowsTransmitter>>>,
  shutdown: BroadcastReceiver<()>,
) {
  let server =
    UdpSocketWrapper::new(Some(self_info.ip_address), self_info.flows_control_port, shutdown).await;
  let mut conn = req_resp::Connection::new(server);
  let mut recv_buff = crate::net_utils::ReceiveBuffer::new();
  // Virgil patch: some devices (Yamaha Tio stage boxes, consoles) send a
  // request we don't know every few seconds; log each kind once (and at
  // most 256 kinds), not twice per request.
  let mut reported_unknown = std::collections::HashSet::<(u16, u16)>::new();
  while conn.should_work() {
    let request = match conn.recv(&mut recv_buff).await {
      Some(v) => v,
      None => continue,
    };

    if request.opcode2().read() == 0 {
      match request.opcode1().read() {
        0x0100 => {
          // request flow
          // TODO add index sanity checks
          let c = request.content();
          if c.len() <= 16 {
            error!("invalid flow request, too short packet: {}", hex::encode(c));
            continue;
          }
          let hostname_offset = make_u16(c[0], c[1]) as usize;
          let sample_rate = u32::from_be_bytes(c[2..6].try_into().unwrap());
          let bits_per_sample = u32::from_be_bytes(c[6..10].try_into().unwrap());
          let one = make_u16(c[10], c[11]);
          if one != 1 {
            warn!("expecting 1, received {one:#x}");
          }
          let num_channels = make_u16(c[12], c[13]);
          let remote_descr_offset = make_u16(c[14], c[15]) as usize;
          let offset = 16 + num_channels as usize * 2 + 6;
          if c.len() < offset + 4 {
            error!("invalid flow request, {num_channels} channels in a {}-byte packet", c.len());
            continue;
          }
          let channel_indices = (0..num_channels as usize)
            .map(|i| {
              let id = make_u16(c[16 + i * 2], c[17 + i * 2]);
              match id {
                0 => None,
                x => Some(x as usize - 1),
              }
            })
            .collect_vec();
          // Virgil patch: after the channel list comes the (packet) offset of
          // a block [u16, u16, fpp, flow name offset]. Current firmware puts
          // that block right there, which the fixed offset assumed; older
          // firmware (original Brooklyn, e.g. RedNet 3: start code 0x1004)
          // puts it after the device name, so follow the pointer.
          let block = make_u16(c[16 + num_channels as usize * 2], c[17 + num_channels as usize * 2]) as usize;
          // (c is the packet after its HEADER_LEN-byte header.)
          let (fpp, rx_flow_name_offset) = if block >= HEADER_LEN && block - HEADER_LEN + 8 <= c.len() {
            let b = block - HEADER_LEN;
            (make_u16(c[b + 4], c[b + 5]), make_u16(c[b + 6], c[b + 7]) as usize)
          } else {
            (make_u16(c[offset], c[offset + 1]), make_u16(c[offset + 2], c[offset + 3]) as usize)
          };

          let req_bytes = request.into_storage();
          let (hostname, rx_flow_name) = match (
            read_0term_str_from_buffer(req_bytes, hostname_offset),
            read_0term_str_from_buffer(req_bytes, rx_flow_name_offset),
          ) {
            // Dante names are short; long ones would overflow responses.
            (Ok(h), Ok(n)) if h.len() <= 63 && n.len() <= 63 => (h.to_owned(), n.to_owned()),
            _ => {
              error!("invalid flow request, bad name offsets: {}", hex::encode(req_bytes));
              continue;
            }
          };

          if req_bytes.len() < remote_descr_offset + 8 {
            error!("packet too short: {}", hex::encode(req_bytes));
            continue;
          }

          if req_bytes[remote_descr_offset] != 0x08 || req_bytes[remote_descr_offset + 1] != 0x02 {
            warn!(
              "expected 0x0802, got 0x{:02x}{:02x}",
              req_bytes[remote_descr_offset],
              req_bytes[remote_descr_offset + 1]
            );
          }
          let rx_port = make_u16(req_bytes[remote_descr_offset + 2], req_bytes[remote_descr_offset + 3]);
          let ip_bytes: [u8; 4] =
            req_bytes[remote_descr_offset + 4..remote_descr_offset + 8].try_into().unwrap();
          let rx_ip = Ipv4Addr::from(ip_bytes);

          info!("{hostname} requesting flow {rx_flow_name} of channel indices {channel_indices:?} at {sample_rate}Hz {bits_per_sample}bit {fpp} fpp to {rx_ip}:{rx_port}");
          if channel_indices.iter().flatten().find(|&&chi| chi >= self_info.tx_channels.len()).is_some() {
            error!("too large channel number, returning error");
            conn.respond_with_code(0x0302u16 /* ??? TODO */, &[]).await;
            continue;
          }
          // Virgil patch: a unicast flow request must name a unicast receiver;
          // otherwise it could take over one of our multicast flows.
          if rx_ip.is_multicast() || rx_ip.is_broadcast() || rx_ip.is_unspecified() {
            error!("flow request to non-unicast address {rx_ip}, returning error");
            conn.respond_with_code(0x0302u16 /* TODO */, &[]).await;
            continue;
          }
          if sample_rate != self_info.sample_rate {
            error!("sample rate mismatch, returning error");
            conn.respond_with_code(FlowControlError::SampleRateMismatch as u16, &[]).await;
            continue;
          }
          if fpp > FPP_MAX {
            error!("too large fpp, returning error");
            conn.respond_with_code(0x0302u16 /* TODO */, &[]).await;
            continue;
          }
          let flow_info = FlowInfo {
            rx_hostname: hostname.into(),
            rx_flow_name: rx_flow_name.into(),
            dst_addr: rx_ip,
            dst_port: rx_port,
            local_channel_indices: channel_indices,
          };
          let result = flows_tx
            .lock()
            .await
            .as_mut()
            .unwrap()
            .add_flow(flow_info, fpp as usize, (bits_per_sample / 8) as usize, None, false)
            .await;
          match result {
            Ok((flow_index, handle)) => {
              conn.respond(&handle).await;
            }
            Err(e) => {
              error!("adding flow failed: {e:?}");
              conn.respond_with_code(FlowControlError::TooManyTXFlows as u16, &[]).await;
            }
          }
        }
        0x0101 => {
          // stop flow
          let handle = if let Ok(handle) = request.content().try_into() {
            handle
          } else {
            error!("packet too short: {}", hex::encode(request.content()));
            continue;
          };
          if let Ok(flow_index) = flows_tx.lock().await.as_mut().unwrap().remove_flow(handle).await {
            info!("stopped flow {handle:?}");
            conn.respond(&[]).await;
          } else {
            warn!("received stop flow request for unknown handle {handle:?}");
            conn.respond_with_code(FlowControlError::FlowNotFound as u16, &[]).await;
          }
        }
        0x0102 => {
          // update flow
          let c = request.content();
          if c.len() < 8 {
            error!("update flow request too short: {}", hex::encode(c));
            continue;
          }
          let handle: FlowHandle = c[0..6].try_into().unwrap();
          let num_channels = make_u16(c[6], c[7]);
          if c.len() < 8 + num_channels as usize * 2 {
            error!("update flow request, {num_channels} channels in a {}-byte packet", c.len());
            continue;
          }

          let channel_indices = (0..num_channels as usize)
            .map(|i| {
              let id = make_u16(c[8 + i * 2], c[9 + i * 2]);
              match id {
                0 => None,
                x => Some(x as usize - 1),
              }
            })
            .collect_vec();

          if let Ok(_flow_index) =
            flows_tx.lock().await.as_mut().unwrap().set_channels(handle, channel_indices.clone()).await
          {
            info!("set channels {channel_indices:?} in flow {handle:?}");
            conn.respond(&[]).await;
          } else {
            warn!("received update flow request for unknown handle {handle:?}");
            conn.respond_with_code(FlowControlError::FlowNotFound as u16, &[]).await;
          }
        }

        x => {
          if reported_unknown.len() < 256 && reported_unknown.insert((x, 0)) {
            info!("received unknown opcode1 {x:#04x} (further ones not logged), content {}", hex::encode(request.content()));
            info!("whole packet: {:?}", hex::encode(request.into_storage()));
          }
        }
      }
    } else {
      let op2 = request.opcode2().read();
      if reported_unknown.len() < 256 && reported_unknown.insert((request.opcode1().read(), op2)) {
        info!("received unknown opcode2 {:#04x} (further ones not logged), content {}", op2, hex::encode(request.content()));
        info!("whole packet: {:?}", hex::encode(request.into_storage()));
      }
    }
  }
  flows_tx.lock().await.as_mut().unwrap().shutdown().await;
}
