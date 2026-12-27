// First time writing Rust by hand in a loooooooong time and learning Bencode
use std::collections::BTreeMap;
#[derive(Debug, PartialEq)]
pub enum Bencode {
    Integer(i64),
    Bytes(Vec<u8>),
    List(Vec<Bencode>),
    Dictionary(BTreeMap<Vec<u8>, Bencode>),
}

pub fn decode(data: &[u8]) -> Result<Bencode, &'static str> {
    let mut budget = 250_000;
    let (value, used) = parse_bencode(data, 0, &mut budget)?;
    if used != data.len() {
        return Err("Unexpected trailing bytes");
    }
    Ok(value)
}

fn parse_string(data: &[u8]) -> Result<(Bencode, usize), &'static str> {
    for i in 0..data.len() {
        if data[i] == b':' {
            let length_bytes = &data[0..i];
            if length_bytes.len() > 1 && length_bytes[0] == b'0' {
                return Err("Leading zeroes in string length");
            }
            let length_str = match std::str::from_utf8(length_bytes) {
                Ok(value) => value,
                Err(_) => return Err("Invalid text"),
            };
            let length = match length_str.parse::<usize>() {
                Ok(value) => value,
                Err(_) => return Err("Invalid number"),
            };
            let start = i + 1;
            let end = match start.checked_add(length) {
                Some(value) => value,
                None => return Err("Integer overflow"),
            };
            if end > data.len() {
                return Err("Invalid string length");
            }
            let value = data[start..end].to_vec();
            return Ok((Bencode::Bytes(value), end));
        }
        if !data[i].is_ascii_digit() {
            return Err("Invalid length prefix");
        }
    }
    Err("No colon was found")
}

fn parse_integer(data: &[u8]) -> Result<(Bencode, usize), &'static str> {
    if data.is_empty() {
        return Err("The input is empty");
    }
    if data[0] != b'i' {
        return Err("Invalid bencode integer prefix");
    }
    for i in 1..data.len() {
        if data[i] == b'e' {
            let numbers_bytes = &data[1..i];
            let numbers_str = match std::str::from_utf8(numbers_bytes) {
                Ok(value) => value,
                Err(_) => return Err("Invalid number bytes"),
            };
            if numbers_str == "-0" {
                return Err("Negative zero is not allowed");
            }
            if numbers_str.starts_with('+') {
                return Err("Leading with '+' is not allowed");
            }
            if numbers_str.starts_with('0') && numbers_str.len() > 1 {
                return Err("Leading zeroes not allowed");
            }
            if numbers_str.starts_with("-0") {
                return Err("Leading with '-0' is not allowed");
            }
            let numbers = match numbers_str.parse::<i64>() {
                Ok(value) => value,
                Err(_) => return Err("Invalid number string"),
            };
            return Ok((Bencode::Integer(numbers), i + 1));
        }
    }
    Err("No ending marker found")
}

fn parse_list(
    data: &[u8],
    depth: usize,
    budget: &mut usize,
) -> Result<(Bencode, usize), &'static str> {
    if data.is_empty() {
        return Err("Input is empty");
    }
    if data[0] != b'l' {
        return Err("Input is not a list");
    }
    let mut values: Vec<Bencode> = Vec::new();
    let mut position = 1;
    while position < data.len() {
        if data[position] == b'e' {
            return Ok((Bencode::List(values), position + 1));
        }
        match parse_bencode(&data[position..], depth + 1, budget) {
            Ok((value, end)) => {
                values.push(value);
                position += end
            }
            Err(error) => return Err(error),
        };
    }
    Err("Couldn't parse list")
}

fn parse_dictionary(
    data: &[u8],
    depth: usize,
    budget: &mut usize,
) -> Result<(Bencode, usize), &'static str> {
    if data.is_empty() {
        return Err("Input is empty");
    }
    if data[0] != b'd' {
        return Err("Input is not a dictionary");
    }
    let mut values: BTreeMap<Vec<u8>, Bencode> = BTreeMap::new();
    let mut position = 1;
    while position < data.len() {
        if data[position] == b'e' {
            return Ok((Bencode::Dictionary(values), position + 1));
        }
        let key = match parse_string(&data[position..]) {
            Ok((Bencode::Bytes(bytes), end)) => {
                position += end;
                bytes
            }
            Ok(_) => return Err("Invalid dictionary key"),
            Err(error) => return Err(error),
        };
        if values
            .last_key_value()
            .is_some_and(|(last, _)| last >= &key)
        {
            return Err("Duplicate or unordered dictionary key");
        }
        let value_result = parse_bencode(&data[position..], depth + 1, budget);
        match value_result {
            Ok((value, end)) => {
                values.insert(key, value);
                position += end;
            }
            Err(error) => return Err(error),
        };
    }
    Err("Unterminated dictionary")
}

fn parse_bencode(
    data: &[u8],
    depth: usize,
    budget: &mut usize,
) -> Result<(Bencode, usize), &'static str> {
    if depth > 64 || *budget == 0 {
        return Err("Bencode structure is too complex");
    }
    *budget -= 1;
    match data.first() {
        Some(b'i') => parse_integer(data),
        Some(b'0'..=b'9') => parse_string(data),
        Some(b'l') => parse_list(data, depth, budget),
        Some(b'd') => parse_dictionary(data, depth, budget),
        _ => Err("Expected a Bencode value"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_and_sample() {
        assert_eq!(
            decode(include_bytes!("../test.torrent")),
            Ok(Bencode::List(vec![Bencode::Bytes(b"tree".to_vec())]))
        );
        assert!(matches!(
            decode(b"d1:ali1ed1:b0:eee"),
            Ok(Bencode::Dictionary(_))
        ));
    }
    #[test]
    fn rejects_bad_input() {
        for data in [
            b"i-0e".as_slice(),
            b"i01e",
            b"05:hello",
            b"6:hello",
            b"de0:",
            b"d1:a0:1:a0:e",
            b"d1:b0:1:a0:e",
            b"d1:ae",
            b"18446744073709551615:a",
            &[b'l'; 65],
        ] {
            assert!(decode(data).is_err());
        }
    }
}
