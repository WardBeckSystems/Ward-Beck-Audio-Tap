// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Sections as text: hexadecimal and base64, as playlists, logs and other tools write them.

use std::fmt;

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Why a text is not hexadecimal or base64.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextError {
    Character(char),
    /// The number of characters does not make whole bytes.
    Length,
}

impl fmt::Display for TextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TextError::Character(character) => write!(formatter, "the character {character:?} does not belong here"),
            TextError::Length => write!(formatter, "the text does not make whole bytes"),
        }
    }
}

impl std::error::Error for TextError {}

/// Gives the bytes as hexadecimal: `0x` and capital letters.
pub fn to_hexadecimal(bytes: &[u8]) -> String {
    bytes.iter().fold(String::from("0x"), |text, byte| text + &format!("{byte:02X}"))
}

/// Reads hexadecimal, with or without `0x` before it.
pub fn from_hexadecimal(text: &str) -> Result<Vec<u8>, TextError> {
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    let digits = digits
        .chars()
        .map(|character| character.to_digit(16).map(|digit| digit as u8).ok_or(TextError::Character(character)))
        .collect::<Result<Vec<u8>, _>>()?;
    if !digits.len().is_multiple_of(2) {
        return Err(TextError::Length);
    }
    Ok(digits.chunks_exact(2).map(|pair| pair[0] << 4 | pair[1]).collect())
}

/// Gives the bytes as base64, padded.
pub fn to_base64(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let value = group.iter().fold(0, |value, byte| value << 8 | u32::from(*byte)) << (8 * (3 - group.len()));
        for place in 0..4 {
            let character = if place <= group.len() { BASE64[(value >> (18 - 6 * place) & 63) as usize] } else { b'=' };
            text.push(character.into());
        }
    }
    text
}

/// Reads base64, with or without its padding.
pub fn from_base64(text: &str) -> Result<Vec<u8>, TextError> {
    let characters = text.trim_end_matches('=');
    let padding = text.len() - characters.len();
    let mut bytes = Vec::with_capacity(characters.len() * 3 / 4);
    let (mut held, mut held_bits) = (0_u32, 0);
    for character in characters.chars() {
        let digit = BASE64.iter().position(|known| char::from(*known) == character).ok_or(TextError::Character(character))?;
        held = held << 6 | digit as u32;
        held_bits += 6;
        if held_bits >= 8 {
            held_bits -= 8;
            bytes.push((held >> held_bits) as u8);
            held &= (1 << held_bits) - 1;
        }
    }
    let padding_fits = padding == 0 || (padding <= 2 && text.len().is_multiple_of(4));
    // 6 bits left over are half a byte lost, and bits that are not 0 belong to a byte that is missing
    if held_bits == 6 || held != 0 || !padding_fits {
        return Err(TextError::Length);
    }
    Ok(bytes)
}
