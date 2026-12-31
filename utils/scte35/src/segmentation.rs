// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The segmentation_descriptor of SCTE (Society of Cable Telecommunications Engineers) 35: what starts or ends at a time_signal (a programme, a chapter, an advertisement …), its
//! length, its UPID (Unique Program Identifier) and who may see it.

use crate::bits::{Reader, Writer};
use crate::{DecodeError, Direction, EncodeError};

/// The UPID type of a list of identifiers, MID().
const IDENTIFIER_LIST: u8 = 0x0D;

/// One segmentation_descriptor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentationDescriptor {
    pub event_identifier: u32,
    /// The segmentation_event_id_compliance_indicator as sent: false says that the event identifier follows section
    /// 9.9.3 of the standard (it names its source). Older senders always set this bit.
    pub event_identifier_compliance_flag: bool,
    /// `None`: the event is cancelled.
    pub details: Option<SegmentationDetails>,
}

/// What a segmentation_descriptor that is not a cancellation says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentationDetails {
    /// The elementary streams that it is about (deprecated by the standard). `None`: the whole programme.
    pub components: Option<Vec<SegmentationComponent>>,
    /// In ticks of the 90 kHz clock, 40 bits. `None`: not told.
    pub duration: Option<u64>,
    /// `None`: delivery is not restricted.
    pub delivery_restrictions: Option<DeliveryRestrictions>,
    pub upid: SegmentationUpid,
    /// The segmentation_type_id; [`segmentation_type_name`] gives its name.
    pub type_identifier: u8,
    pub segment_number: u8,
    pub segments_expected: u8,
    /// Present only when the sender added these two fields. The standard gives them a meaning for the start types 0x30,
    /// 0x32, 0x34, 0x36, 0x38, 0x3A, 0x3C, 0x3E, 0x44 and 0x46.
    pub sub_segments: Option<SubSegments>,
    /// Bytes after the fields that the 2023 standard has, as sent.
    pub additional_bytes: Vec<u8>,
}

/// One elementary stream of a segmentation_descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentationComponent {
    pub component_tag: u8,
    /// The pts_offset: added to the effective time of the command, in ticks of the 90 kHz clock.
    pub time_offset: u64,
}

/// Who may see the segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryRestrictions {
    pub web_delivery_allowed: bool,
    pub no_regional_blackout: bool,
    pub archive_allowed: bool,
    /// 0 to 2: this group of devices is restricted. 3: none is.
    pub device_restrictions: u8,
}

/// The place of a segment in a collection of smaller ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubSegments {
    pub number: u8,
    pub expected: u8,
}

/// The identifier of what is segmented.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SegmentationUpid {
    /// The segmentation_upid_type; [`SegmentationUpid::type_name`] gives its name.
    pub upid_type: u8,
    pub bytes: Vec<u8>,
}

impl SegmentationUpid {
    /// Gives the name of the type, or an empty text for a reserved one.
    pub fn type_name(&self) -> &'static str {
        match self.upid_type {
            0x00 => "Not Used",
            0x01 => "User Defined",
            0x02 => "ISCI",
            0x03 => "Ad-ID",
            0x04 => "UMID",
            0x05 | 0x06 => "ISAN",
            0x07 => "TID",
            0x08 => "AiringID",
            0x09 => "ADI",
            0x0A => "EIDR",
            0x0B => "ATSC Content Identifier",
            0x0C => "MPU",
            0x0D => "MID",
            0x0E => "ADS Information",
            0x0F => "URI",
            0x10 => "UUID",
            0x11 => "SCR",
            _ => "",
        }
    }

    /// Gives the length that the standard fixes for the type. `None`: any length.
    pub fn fixed_length(&self) -> Option<usize> {
        match self.upid_type {
            0x00 => Some(0),
            0x02 | 0x05 | 0x08 => Some(8),
            0x03 | 0x06 | 0x07 | 0x0A => Some(12),
            0x04 => Some(32),
            0x10 => Some(16),
            _ => None,
        }
    }

    /// Tells if the length is the one of the type. Why: a wrong length does not damage the rest of the cue, so reading
    /// accepts it, and a judge tells it.
    pub fn has_valid_length(&self) -> bool {
        self.fixed_length().is_none_or(|length| length == self.bytes.len())
    }

    /// Gives each identifier: those in the list for type 0x0D (MID), else this one.
    pub fn identifiers(&self) -> Result<Vec<SegmentationUpid>, DecodeError> {
        if self.upid_type != IDENTIFIER_LIST {
            return Ok(vec![self.clone()]);
        }
        let mut reader = Reader::new(&self.bytes);
        let mut identifiers = Vec::new();
        while !reader.rest().is_empty() {
            identifiers.push(SegmentationUpid::read(&mut reader)?);
        }
        Ok(identifiers)
    }

    /// Makes one identifier, of type 0x0D (MID), from a list.
    pub fn list(identifiers: &[SegmentationUpid]) -> Result<SegmentationUpid, EncodeError> {
        let mut writer = Writer::default();
        for identifier in identifiers {
            identifier.write(&mut writer)?;
        }
        Ok(SegmentationUpid { upid_type: IDENTIFIER_LIST, bytes: writer.finish() })
    }

    fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        let upid_type = reader.byte("segmentation_upid_type")?;
        let length = reader.byte("segmentation_upid_length")?;
        Ok(SegmentationUpid { upid_type, bytes: reader.take("segmentation_upid", length.into())?.to_vec() })
    }

    fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.bits("segmentation_upid_type", self.upid_type.into(), 8)?;
        writer.counted("segmentation_upid_length", 8, &self.bytes)
    }
}

impl SegmentationDescriptor {
    /// Reads the fields after the owner of the descriptor.
    pub(crate) fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        let event_identifier = reader.double_word("segmentation_event_id")?;
        let cancelled = reader.flag("segmentation_event_cancel_indicator")?;
        let event_identifier_compliance_flag = reader.flag("segmentation_event_id_compliance_indicator")?;
        reader.bits("reserved", 6)?;
        let details = if cancelled { None } else { Some(SegmentationDetails::read(reader)?) };
        Ok(SegmentationDescriptor { event_identifier, event_identifier_compliance_flag, details })
    }

    pub(crate) fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.bits("segmentation_event_id", self.event_identifier.into(), 32)?;
        writer.flag(self.details.is_none())?;
        writer.flag(self.event_identifier_compliance_flag)?;
        writer.reserved(6)?;
        self.details.as_ref().map_or(Ok(()), |details| details.write(writer))
    }

    /// Tells if this segment is a splice out of the programme or back into it. `None`: neither, or cancelled.
    ///
    /// The standard does not say which types are splices. Here they are the break (0x22), the provider and distributor
    /// advertisements (0x30, 0x32), placement opportunities (0x34, 0x36) and advertisement blocks (0x44, 0x46), and the
    /// end code after each. Overlays and promotions are not.
    pub fn direction(&self) -> Option<Direction> {
        match self.details.as_ref()?.type_identifier {
            0x22 | 0x30 | 0x32 | 0x34 | 0x36 | 0x44 | 0x46 => Some(Direction::Out),
            0x23 | 0x31 | 0x33 | 0x35 | 0x37 | 0x45 | 0x47 => Some(Direction::In),
            _ => None,
        }
    }
}

impl SegmentationDetails {
    fn read(reader: &mut Reader) -> Result<Self, DecodeError> {
        let whole_program = reader.flag("program_segmentation_flag")?;
        let has_duration = reader.flag("segmentation_duration_flag")?;
        let delivery_restrictions = DeliveryRestrictions::read(reader)?;
        let components = if whole_program { None } else { Some(read_components(reader)?) };
        let duration = if has_duration { Some(reader.bits("segmentation_duration", 40)?) } else { None };
        let upid = SegmentationUpid::read(reader)?;
        upid.identifiers()?;
        let type_identifier = reader.byte("segmentation_type_id")?;
        let segment_number = reader.byte("segment_num")?;
        let segments_expected = reader.byte("segments_expected")?;
        let sub_segments = if reader.rest().is_empty() {
            None
        } else {
            Some(SubSegments { number: reader.byte("sub_segment_num")?, expected: reader.byte("sub_segments_expected")? })
        };
        let additional_bytes = reader.take("splice_descriptor", reader.rest().len())?.to_vec();
        Ok(SegmentationDetails {
            components,
            duration,
            delivery_restrictions,
            upid,
            type_identifier,
            segment_number,
            segments_expected,
            sub_segments,
            additional_bytes,
        })
    }

    fn write(&self, writer: &mut Writer) -> Result<(), EncodeError> {
        self.upid.identifiers().map_err(|_| EncodeError::IdentifierList)?;
        writer.flag(self.components.is_none())?;
        writer.flag(self.duration.is_some())?;
        DeliveryRestrictions::write(self.delivery_restrictions, writer)?;
        if let Some(components) = &self.components {
            write_components(components, writer)?;
        }
        if let Some(duration) = self.duration {
            writer.bits("segmentation_duration", duration, 40)?;
        }
        self.upid.write(writer)?;
        writer.bytes(&[self.type_identifier, self.segment_number, self.segments_expected]);
        match self.sub_segments {
            Some(SubSegments { number, expected }) => writer.bytes(&[number, expected]),
            None if !self.additional_bytes.is_empty() => return Err(EncodeError::AdditionalBytes),
            None => {}
        }
        writer.bytes(&self.additional_bytes);
        Ok(())
    }
}

impl DeliveryRestrictions {
    /// Reads the delivery_not_restricted_flag and the five bits after it.
    fn read(reader: &mut Reader) -> Result<Option<Self>, DecodeError> {
        if reader.flag("delivery_not_restricted_flag")? {
            reader.bits("reserved", 5)?;
            return Ok(None);
        }
        Ok(Some(DeliveryRestrictions {
            web_delivery_allowed: reader.flag("web_delivery_allowed_flag")?,
            no_regional_blackout: reader.flag("no_regional_blackout_flag")?,
            archive_allowed: reader.flag("archive_allowed_flag")?,
            device_restrictions: reader.bits("device_restrictions", 2)? as u8,
        }))
    }

    fn write(restrictions: Option<Self>, writer: &mut Writer) -> Result<(), EncodeError> {
        writer.flag(restrictions.is_none())?;
        let Some(restrictions) = restrictions else { return writer.reserved(5) };
        writer.flag(restrictions.web_delivery_allowed)?;
        writer.flag(restrictions.no_regional_blackout)?;
        writer.flag(restrictions.archive_allowed)?;
        writer.bits("device_restrictions", restrictions.device_restrictions.into(), 2)
    }
}

fn read_components(reader: &mut Reader) -> Result<Vec<SegmentationComponent>, DecodeError> {
    let count = reader.byte("component_count")?;
    if count == 0 {
        return Err(DecodeError::NoComponents);
    }
    (0..count)
        .map(|_| {
            let component_tag = reader.byte("component_tag")?;
            reader.bits("reserved", 7)?;
            Ok(SegmentationComponent { component_tag, time_offset: reader.bits("pts_offset", 33)? })
        })
        .collect()
}

fn write_components(components: &[SegmentationComponent], writer: &mut Writer) -> Result<(), EncodeError> {
    if components.is_empty() {
        return Err(EncodeError::NoComponents);
    }
    writer.bits("component_count", components.len() as u64, 8)?;
    components.iter().try_for_each(|component| {
        writer.bits("component_tag", component.component_tag.into(), 8)?;
        writer.reserved(7)?;
        writer.bits("pts_offset", component.time_offset, 33)
    })
}

/// The segmentation types (SCTE 35 2023r1, table 23).
const TYPE_NAMES: [(u8, &str); 48] = [
    (0x00, "Not Indicated"),
    (0x01, "Content Identification"),
    (0x02, "Private"),
    (0x10, "Program Start"),
    (0x11, "Program End"),
    (0x12, "Program Early Termination"),
    (0x13, "Program Breakaway"),
    (0x14, "Program Resumption"),
    (0x15, "Program Runover Planned"),
    (0x16, "Program Runover Unplanned"),
    (0x17, "Program Overlap Start"),
    (0x18, "Program Blackout Override"),
    (0x19, "Program Join"),
    (0x1A, "Program Immediate Resumption"),
    (0x20, "Chapter Start"),
    (0x21, "Chapter End"),
    (0x22, "Break Start"),
    (0x23, "Break End"),
    (0x24, "Opening Credit Start"),
    (0x25, "Opening Credit End"),
    (0x26, "Closing Credit Start"),
    (0x27, "Closing Credit End"),
    (0x30, "Provider Advertisement Start"),
    (0x31, "Provider Advertisement End"),
    (0x32, "Distributor Advertisement Start"),
    (0x33, "Distributor Advertisement End"),
    (0x34, "Provider Placement Opportunity Start"),
    (0x35, "Provider Placement Opportunity End"),
    (0x36, "Distributor Placement Opportunity Start"),
    (0x37, "Distributor Placement Opportunity End"),
    (0x38, "Provider Overlay Placement Opportunity Start"),
    (0x39, "Provider Overlay Placement Opportunity End"),
    (0x3A, "Distributor Overlay Placement Opportunity Start"),
    (0x3B, "Distributor Overlay Placement Opportunity End"),
    (0x3C, "Provider Promo Start"),
    (0x3D, "Provider Promo End"),
    (0x3E, "Distributor Promo Start"),
    (0x3F, "Distributor Promo End"),
    (0x40, "Unscheduled Event Start"),
    (0x41, "Unscheduled Event End"),
    (0x42, "Alternate Content Opportunity Start"),
    (0x43, "Alternate Content Opportunity End"),
    (0x44, "Provider Ad Block Start"),
    (0x45, "Provider Ad Block End"),
    (0x46, "Distributor Ad Block Start"),
    (0x47, "Distributor Ad Block End"),
    (0x50, "Network Start"),
    (0x51, "Network End"),
];

/// Gives the name of a segmentation_type_id, or an empty text for a reserved one.
pub fn segmentation_type_name(type_identifier: u8) -> &'static str {
    TYPE_NAMES.iter().find(|(number, _)| *number == type_identifier).map_or("", |(_, name)| name)
}
