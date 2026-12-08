//! Streaming CSV reader for GTFS files.
//!
//! Holds one small input buffer and one record at a time, never the whole file.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{ByteSource, Error};

/// A single CSV record. Reused across calls to avoid reallocating.
#[derive(Debug, Default)]
pub struct Record {
    data: String,
    ends: Vec<usize>,
}

impl Record {
    /// The field at `index`, or `""` if the record is short.
    pub fn get(&self, index: usize) -> &str {
        let Some(&end) = self.ends.get(index) else {
            return "";
        };
        let start = if index == 0 { 0 } else { self.ends[index - 1] };
        &self.data[start..end]
    }

    /// Number of fields.
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// True when the record has no fields.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

const INPUT_BUF: usize = 4096;

/// Reads a GTFS CSV file one record at a time.
#[derive(Debug)]
pub struct CsvReader<S> {
    src: S,
    file: &'static str,
    headers: Vec<String>,
    rdr: csv_core::Reader,
    input: Vec<u8>,
    pos: usize,
    len: usize,
    eof: bool,
    started: bool,
    line: u64,
    out: Vec<u8>,
    ends: Vec<usize>,
}

impl<S: ByteSource> CsvReader<S> {
    /// Opens a reader and consumes the header row. `file` names the file in errors.
    pub fn new(src: S, file: &'static str) -> Result<Self, Error> {
        let mut r = CsvReader {
            src,
            file,
            headers: Vec::new(),
            rdr: csv_core::Reader::new(),
            input: alloc::vec![0; INPUT_BUF],
            pos: 0,
            len: 0,
            eof: false,
            started: false,
            line: 0,
            out: alloc::vec![0; 256],
            ends: alloc::vec![0; 16],
        };
        let mut rec = Record::default();
        if r.next_record(&mut rec)? {
            r.headers = (0..rec.len()).map(|i| rec.get(i).trim().into()).collect();
        }
        Ok(r)
    }

    /// Index of the column named `name`, if present.
    pub fn column(&self, name: &str) -> Option<usize> {
        self.headers.iter().position(|h| h == name)
    }

    /// Like [`column`](Self::column) but required.
    pub fn require(&self, name: &'static str) -> Result<usize, Error> {
        self.column(name).ok_or(Error::MissingColumn {
            file: self.file,
            column: name,
        })
    }

    /// Line number of the most recently read record (header is line 1).
    pub fn line(&self) -> u64 {
        self.line
    }

    /// Reads the next record into `rec`. Returns `false` at end of file.
    pub fn next_record(&mut self, rec: &mut Record) -> Result<bool, Error> {
        loop {
            if !self.read_raw()? {
                return Ok(false);
            }
            // A lone empty field is a blank line.
            if self.ends.len() == 1 && self.ends[0] == 0 {
                continue;
            }
            rec.ends.clear();
            rec.ends.extend_from_slice(&self.ends);
            let bytes = &self.out[..self.ends.last().copied().unwrap_or(0)];
            let text = core::str::from_utf8(bytes).map_err(|_| Error::InvalidUtf8 {
                file: self.file,
                line: self.line,
            })?;
            rec.data.clear();
            rec.data.push_str(text);
            return Ok(true);
        }
    }

    /// Reads one raw record into `self.out` / `self.ends` (truncated to the
    /// record's field count). Returns `false` at end of input.
    fn read_raw(&mut self) -> Result<bool, Error> {
        use csv_core::ReadRecordResult as R;
        let (mut nout, mut nends) = (0, 0);
        self.ends.resize(self.ends.capacity().max(16), 0);
        loop {
            while self.pos == self.len && !self.eof {
                self.fill()?;
            }
            let (res, nin, o, e) = self.rdr.read_record(
                &self.input[self.pos..self.len],
                &mut self.out[nout..],
                &mut self.ends[nends..],
            );
            self.pos += nin;
            // csv-core reports field ends relative to the whole record, not to
            // this call's output slice, so no adjustment is needed.
            nout += o;
            nends += e;
            match res {
                R::InputEmpty => {}
                R::OutputFull => {
                    let n = self.out.len() * 2;
                    self.out.resize(n, 0);
                }
                R::OutputEndsFull => {
                    let n = self.ends.len() * 2;
                    self.ends.resize(n, 0);
                }
                R::Record => {
                    self.line += 1;
                    self.ends.truncate(nends);
                    return Ok(true);
                }
                R::End => return Ok(false),
            }
        }
    }

    fn fill(&mut self) -> Result<(), Error> {
        self.pos = 0;
        self.len = self.src.read(&mut self.input)?;
        if self.len == 0 {
            self.eof = true;
        } else if !self.started {
            self.started = true;
            const BOM: &[u8] = b"\xEF\xBB\xBF";
            // Resolve a possible BOM before passing any bytes to the CSV parser.
            while self.len < BOM.len() && BOM.starts_with(&self.input[..self.len]) {
                let read = self.src.read(&mut self.input[self.len..])?;
                if read == 0 {
                    self.eof = true;
                    break;
                }
                self.len += read;
            }
            if self.input[..self.len].starts_with(BOM) {
                self.pos = BOM.len();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    use crate::testutil::Trickle;

    fn rows<S: ByteSource>(mut r: CsvReader<S>) -> Vec<Vec<String>> {
        let mut rec = Record::default();
        let mut out = vec![];
        while r.next_record(&mut rec).unwrap() {
            out.push((0..rec.len()).map(|i| rec.get(i).into()).collect());
        }
        out
    }

    #[test]
    fn reads_headers_and_records() {
        let r = CsvReader::new(&b"stop_id,stop_name\n1,Pike\n2,Pine\n"[..], "stops.txt").unwrap();
        assert_eq!(r.column("stop_name"), Some(1));
        assert_eq!(r.column("nope"), None);
        assert_eq!(rows(r), vec![vec!["1", "Pike"], vec!["2", "Pine"]]);
    }

    #[test]
    fn handles_quotes_commas_and_escaped_quotes() {
        let r = CsvReader::new(&b"a,b\n\"x, y\",\"say \"\"hi\"\"\"\n"[..], "t").unwrap();
        assert_eq!(rows(r), vec![vec!["x, y", "say \"hi\""]]);
    }

    #[test]
    fn strips_bom_crlf_and_blank_lines_and_tolerates_missing_final_newline() {
        let r = CsvReader::new(&b"\xEF\xBB\xBFid,name\r\n\r\n1,A\r\n2,B"[..], "t").unwrap();
        assert_eq!(r.column("id"), Some(0));
        assert_eq!(rows(r), vec![vec!["1", "A"], vec!["2", "B"]]);
    }

    #[test]
    fn strips_bom_split_across_reads_before_a_quoted_header() {
        let data = b"\xEF\xBB\xBF\"id\",name\n1,A\n";
        let r = CsvReader::new(Trickle(data), "t").unwrap();
        assert_eq!(r.column("id"), Some(0));
        assert_eq!(rows(r), vec![vec!["1", "A"]]);
    }

    #[test]
    fn handles_bom_delivered_as_exact_first_chunk_and_bom_only_input() {
        struct Chunked<'a>(&'a [&'a [u8]]);
        impl ByteSource for Chunked<'_> {
            fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
                let Some((head, tail)) = self.0.split_first() else {
                    return Ok(0);
                };
                self.0 = tail;
                let n = head.len().min(buf.len());
                buf[..n].copy_from_slice(&head[..n]);
                Ok(n)
            }
        }

        let r = CsvReader::new(Chunked(&[b"\xEF\xBB\xBF", b"id,name\n1,A\n"]), "t").unwrap();
        assert_eq!(r.column("id"), Some(0));
        assert_eq!(rows(r), vec![vec!["1", "A"]]);

        let empty = CsvReader::new(Trickle(b"\xEF\xBB\xBF"), "t").unwrap();
        assert_eq!(empty.column("id"), None);
        assert!(rows(empty).is_empty());

        let err = CsvReader::new(Trickle(b"\xEF\xBB"), "t").unwrap_err();
        assert_eq!(err, Error::InvalidUtf8 { file: "t", line: 1 });
    }

    #[test]
    fn trims_header_whitespace() {
        let r = CsvReader::new(&b"stop_id, stop_name \n1,A\n"[..], "t").unwrap();
        assert_eq!(r.column("stop_name"), Some(1));
    }

    #[test]
    fn records_split_across_reads() {
        let data = b"id,name\n1,\"long, quoted\"\n2,B\n";
        let r = CsvReader::new(Trickle(data), "t").unwrap();
        assert_eq!(rows(r), vec![vec!["1", "long, quoted"], vec!["2", "B"]]);
    }

    #[test]
    fn short_records_read_as_empty_fields() {
        let mut r = CsvReader::new(&b"a,b,c\n1\n"[..], "t").unwrap();
        let mut rec = Record::default();
        assert!(r.next_record(&mut rec).unwrap());
        assert_eq!(rec.get(0), "1");
        assert_eq!(rec.get(2), "");
    }

    #[test]
    fn tracks_line_numbers() {
        let mut r = CsvReader::new(&b"a\n1\n2\n"[..], "t").unwrap();
        let mut rec = Record::default();
        r.next_record(&mut rec).unwrap();
        r.next_record(&mut rec).unwrap();
        assert_eq!(r.line(), 3);
    }

    #[test]
    fn require_reports_missing_columns() {
        let r = CsvReader::new(&b"a\n"[..], "stops.txt").unwrap();
        assert_eq!(
            r.require("stop_id").unwrap_err(),
            Error::MissingColumn {
                file: "stops.txt",
                column: "stop_id"
            }
        );
    }

    #[test]
    fn rejects_invalid_utf8() {
        let mut r = CsvReader::new(&b"a\n\xFF\n"[..], "stops.txt").unwrap();
        let mut rec = Record::default();
        assert_eq!(
            r.next_record(&mut rec).unwrap_err(),
            Error::InvalidUtf8 {
                file: "stops.txt",
                line: 2
            }
        );
    }
}
