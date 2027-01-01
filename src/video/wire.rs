//! HAP video transport. Use the verified session's per-stream data channel
//! and authenticate each AVCC access unit with its complete packet header.
use anyhow::{Context, Result, ensure};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, aead::AeadInOut};
use cidermill_airplay::{
    NtpTimestamp,
    mirror::{
        AvcConfig, MAX_FRAME_BYTES, PacketHeader, PayloadKind,
        avc::{self, NAL_AUD, NAL_IDR, NAL_PPS, NAL_SPS},
        packet::{IDR_FLAG, OPTION_H264, header_from_ntp},
    },
    pairing::SessionKeys,
};
use std::io::Write;

pub struct Writer {
    cipher: ChaCha20Poly1305,
    sequence: u64,
    config: Option<AvcConfig>,
}

impl Writer {
    pub fn new(session: &SessionKeys, stream: u64) -> Result<Self> {
        let (write, _) = session.data_stream_keys(stream.try_into()?)?;
        Ok(Self {
            cipher: ChaCha20Poly1305::new(&write.into()),
            sequence: 0,
            config: None,
        })
    }

    pub fn heartbeat(output: &mut impl Write) -> Result<()> {
        let mut packet = PacketHeader::new(PayloadKind::Heartbeat, 0, 0);
        packet.option = 0x1e;
        output.write_all(&packet.encode())?;
        Ok(())
    }

    pub fn send(
        &mut self,
        output: &mut impl Write,
        data: &[u8],
        timestamp: NtpTimestamp,
    ) -> Result<()> {
        ensure!(
            data.len() <= MAX_FRAME_BYTES as usize,
            "Fotograma demasiado grande."
        );
        let at = header_from_ntp(timestamp);
        let (mut sps, mut pps) = (None, None);
        let mut idr = false;
        let mut slices = Vec::new();
        for unit in avc::split_annex_b(data) {
            ensure!(
                unit.first().is_some_and(|b| b & 0x80 == 0),
                "Unidad AVC inválida."
            );
            match avc::nal_type(unit) {
                Some(NAL_SPS) => sps = Some(unit),
                Some(NAL_PPS) => pps = Some(unit),
                Some(NAL_AUD) => {}
                kind => {
                    idr |= kind == Some(NAL_IDR);
                    slices.push(unit);
                }
            }
        }
        let changed = sps.is_some() || pps.is_some();
        if changed {
            let old = self.config.as_ref();
            let sps = sps
                .or_else(|| old.map(|c| c.sps.as_slice()))
                .context("Falta SPS.")?;
            let pps = pps
                .or_else(|| old.map(|c| c.pps.as_slice()))
                .context("Falta PPS.")?;
            self.config = Some(AvcConfig::from_parameter_sets(sps, pps)?);
        }
        let config = self
            .config
            .as_ref()
            .context("Falta la configuración de vídeo.")?;
        if idr || changed {
            let size = avc::parse_sps(&config.sps)?;
            ensure!(size.within_bounds(), "Resolución no compatible.");
            let mut record = config.encode();
            record.extend_from_slice(&[2, 0, 0, 0]);
            let mut header =
                PacketHeader::new(PayloadKind::CodecConfig, record.len().try_into()?, at);
            header.option = OPTION_H264;
            header.dimensions.width = size.width as f32;
            header.dimensions.height = size.height as f32;
            header.dimensions.source_width = header.dimensions.width;
            header.dimensions.source_height = header.dimensions.height;
            output.write_all(&header.encode())?;
            output.write_all(&record)?;
        }
        if slices.is_empty() {
            return Ok(());
        }
        let mut frame = avc::to_avcc(slices)?;
        let mut header = PacketHeader::new(PayloadKind::Video, (frame.len() + 16).try_into()?, at);
        if idr {
            header.flags = IDR_FLAG;
        }
        let aad = header.encode();
        let mut nonce = [0; 12];
        nonce[4..].copy_from_slice(&self.sequence.to_le_bytes());
        self.sequence = self
            .sequence
            .checked_add(1)
            .context("Sesión de vídeo agotada.")?;
        self.cipher
            .encrypt_in_place(&nonce.into(), &aad, &mut frame)
            .map_err(|_| anyhow::anyhow!("No se pudo proteger el fotograma."))?;
        output.write_all(&aad)?;
        output.write_all(&frame)?;
        Ok(())
    }
}
