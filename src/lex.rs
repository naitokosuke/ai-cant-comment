use crate::lang::Lang;

#[derive(Clone, Copy, Debug)]
pub struct Raw {
    pub start: usize,
    pub end: usize,
    pub docstring: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flow {
    Next,
    Exit,
    Pass,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Eof,
    Brace,
    Paren,
    PyHole,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prev {
    Op,
    Word(usize, usize),
    Value,
}

struct Heredoc {
    tag: Vec<u8>,
    indented: bool,
    tabs: bool,
}

struct Lx<'a> {
    s: &'a [u8],
    i: usize,
    lang: Lang,
    out: Vec<Raw>,
    prev: Prev,
    pending: Vec<Heredoc>,
    py_start: bool,
    py_compound: bool,
    py_colon: bool,
    py_depth: i32,
}

pub fn scan(lang: Lang, src: &str) -> Vec<Raw> {
    let mut lx = Lx {
        s: src.as_bytes(),
        i: 0,
        lang,
        out: Vec::new(),
        prev: Prev::Op,
        pending: Vec::new(),
        py_start: true,
        py_compound: false,
        py_colon: false,
        py_depth: 0,
    };
    match lang {
        Lang::Html => lx.html(),
        Lang::Yaml => lx.yaml(),
        Lang::Php => lx.php_text(),
        _ => {
            if matches!(lang, Lang::JavaScript | Lang::TypeScript | Lang::Tsx) && lx.starts(b"#!") {
                lx.i = lx.eol(0);
            }
            lx.code(Stop::Eof);
        }
    }
    let mut out = lx.out;
    out.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    out
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

fn utf8_len(c: u8) -> usize {
    match c {
        0xF0..=0xFF => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

const JS_REGEX_KEYWORDS: &[&[u8]] = &[
    b"return",
    b"typeof",
    b"instanceof",
    b"in",
    b"of",
    b"new",
    b"delete",
    b"void",
    b"throw",
    b"case",
    b"do",
    b"else",
    b"yield",
    b"await",
    b"extends",
];

const RUBY_REGEX_KEYWORDS: &[&[u8]] = &[
    b"if", b"elsif", b"unless", b"while", b"until", b"when", b"and", b"or", b"not", b"return",
    b"puts", b"in", b"then", b"else", b"do", b"case", b"raise", b"yield",
];

const PY_COMPOUND: &[&[u8]] = &[
    b"def", b"class", b"if", b"elif", b"else", b"for", b"while", b"try", b"except", b"finally",
    b"with", b"async", b"match", b"case",
];

impl Lx<'_> {
    fn at(&self, k: usize) -> u8 {
        *self.s.get(k).unwrap_or(&0)
    }

    fn c(&self, off: usize) -> u8 {
        self.at(self.i + off)
    }

    fn starts(&self, pat: &[u8]) -> bool {
        self.s[self.i..].starts_with(pat)
    }

    fn starts_ci(&self, pat: &[u8]) -> bool {
        self.s.len() >= self.i + pat.len()
            && self.s[self.i..self.i + pat.len()].eq_ignore_ascii_case(pat)
    }

    fn eol(&self, from: usize) -> usize {
        self.s[from..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(self.s.len(), |p| from + p)
    }

    fn at_line_start(&self) -> bool {
        self.i == 0 || self.s[self.i - 1] == b'\n'
    }

    fn push(&mut self, start: usize, mut end: usize, docstring: bool) {
        while end > start && self.s[end - 1] == b'\r' {
            end -= 1;
        }
        self.out.push(Raw {
            start,
            end,
            docstring,
        });
    }

    fn line_comment(&mut self) {
        let start = self.i;
        let mut end = self.eol(self.i);
        if matches!(self.lang, Lang::C | Lang::Cpp) {
            loop {
                let mut k = end;
                while k > start && self.s[k - 1] == b'\r' {
                    k -= 1;
                }
                if end < self.s.len() && k > start && self.s[k - 1] == b'\\' {
                    end = self.eol(end + 1);
                } else {
                    break;
                }
            }
        }
        if self.lang == Lang::Php {
            if let Some(p) = self.s[start..end].windows(2).position(|w| w == b"?>") {
                end = start + p;
            }
        }
        self.i = end;
        self.push(start, end, false);
    }

    fn block_comment(&mut self, open: &[u8], close: &[u8], nested: bool) {
        let start = self.i;
        self.i += open.len();
        let mut depth = 1;
        while self.i < self.s.len() {
            if nested && self.starts(open) {
                depth += 1;
                self.i += open.len();
            } else if self.starts(close) {
                self.i += close.len();
                depth -= 1;
                if depth == 0 {
                    break;
                }
            } else {
                self.i += 1;
            }
        }
        self.i = self.i.min(self.s.len());
        self.push(start, self.i, false);
    }

    fn quoted(&mut self, q: u8, escapes: bool, multiline: bool) {
        self.i += 1;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if escapes && c == b'\\' {
                self.i += 2;
            } else if c == q {
                self.i += 1;
                break;
            } else if c == b'\n' && !multiline {
                break;
            } else {
                self.i += 1;
            }
        }
        self.i = self.i.min(self.s.len());
        self.prev = Prev::Value;
    }

    fn doubled_quote(&mut self, q: u8, holes: bool) {
        self.i += 1;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c == q && self.c(1) == q {
                self.i += 2;
            } else if c == q {
                self.i += 1;
                break;
            } else if holes && c == b'{' && self.c(1) == b'{' {
                self.i += 2;
            } else if holes && c == b'{' {
                self.i += 1;
                self.code(Stop::Brace);
            } else {
                self.i += 1;
            }
        }
        self.i = self.i.min(self.s.len());
        self.prev = Prev::Value;
    }

    fn run_of(&self, k: usize, c: u8) -> usize {
        self.s[k..].iter().take_while(|&&x| x == c).count()
    }

    fn until_run(&mut self, c: u8, n: usize, escapes: bool) {
        while self.i < self.s.len() {
            if escapes && self.s[self.i] == b'\\' {
                self.i += 2;
                continue;
            }
            if self.s[self.i] == c {
                let r = self.run_of(self.i, c);
                self.i += r;
                if r >= n {
                    break;
                }
                continue;
            }
            self.i += 1;
        }
        self.i = self.i.min(self.s.len());
        self.prev = Prev::Value;
    }

    fn template(&mut self, q: u8, hole: &[u8], escapes: bool, multiline: bool, close_len: usize) {
        self.i += close_len;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if escapes && c == b'\\' {
                if self.lang == Lang::Swift && self.c(1) == b'(' {
                    self.i += 2;
                    self.code(Stop::Paren);
                    continue;
                }
                self.i += 2;
                continue;
            }
            if c == q && self.run_of(self.i, q) >= close_len {
                self.i += if close_len == 1 {
                    1
                } else {
                    self.run_of(self.i, q)
                };
                break;
            }
            if !multiline && c == b'\n' {
                break;
            }
            if c == b'\n' && !self.pending.is_empty() {
                self.i += 1;
                self.skip_heredoc_bodies();
                continue;
            }
            if !hole.is_empty() && self.starts(hole) {
                if self.lang == Lang::Scala && self.c(1) == b'$' {
                    self.i += 2;
                    continue;
                }
                if self.lang == Lang::Hcl && self.i > 0 && self.s[self.i - 1] == c && c == b'$' {
                    self.i += 1;
                    continue;
                }
                self.i += hole.len();
                self.code(Stop::Brace);
                continue;
            }
            if self.lang == Lang::Hcl && c == b'%' && self.c(1) == b'{' {
                self.i += 2;
                self.code(Stop::Brace);
                continue;
            }
            self.i += 1;
        }
        self.i = self.i.min(self.s.len());
        self.prev = Prev::Value;
    }

    fn char_or_tick(&mut self) {
        if self.c(1) == b'\\' {
            let save = self.i;
            self.i += 1;
            while self.i < self.s.len() && self.s[self.i] != b'\'' && self.s[self.i] != b'\n' {
                if self.s[self.i] == b'\\' {
                    self.i += 1;
                }
                self.i += 1;
            }
            if self.at(self.i) == b'\'' {
                self.i += 1;
            } else {
                self.i = save + 1;
            }
            self.prev = Prev::Value;
            return;
        }
        let n = utf8_len(self.c(1));
        if self.c(1) != 0 && self.c(1) != b'\n' && self.c(1 + n) == b'\'' {
            self.i += 2 + n;
            self.prev = Prev::Value;
        } else {
            self.i += 1;
        }
    }

    fn regex_allowed(&self) -> bool {
        match self.prev {
            Prev::Op => true,
            Prev::Value => false,
            Prev::Word(a, b) => {
                let w = &self.s[a..b];
                if w.first().is_some_and(u8::is_ascii_digit) {
                    return false;
                }
                let list = if self.lang == Lang::Ruby {
                    RUBY_REGEX_KEYWORDS
                } else {
                    JS_REGEX_KEYWORDS
                };
                list.contains(&w)
            }
        }
    }

    fn regex(&mut self) -> bool {
        let save = self.i;
        self.i += 1;
        let mut class = false;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c == b'\\' {
                self.i += 2;
                continue;
            }
            if c == b'\n' && self.lang != Lang::Ruby {
                self.i = save;
                return false;
            }
            if self.lang == Lang::Ruby && c == b'#' && self.c(1) == b'{' {
                self.i += 2;
                self.code(Stop::Brace);
                continue;
            }
            if !class && c == b'(' && self.c(1) == b'?' && self.c(2) == b'#' {
                while self.i < self.s.len() && self.s[self.i] != b')' {
                    self.i += 1;
                }
                continue;
            }
            if c == b'[' {
                class = true;
            } else if c == b']' {
                class = false;
            } else if c == b'/' && !class {
                self.i += 1;
                while is_ident(self.at(self.i)) {
                    self.i += 1;
                }
                self.prev = Prev::Value;
                return true;
            }
            self.i += 1;
        }
        self.i = save;
        false
    }

    fn jsx(&mut self) -> bool {
        let save = (self.i, self.out.len(), self.prev);
        if self.jsx_element() {
            self.prev = Prev::Value;
            true
        } else {
            self.i = save.0;
            self.out.truncate(save.1);
            self.prev = save.2;
            false
        }
    }

    fn jsx_element(&mut self) -> bool {
        self.i += 1;
        if self.at(self.i) == b'>' {
            self.i += 1;
            return self.jsx_children();
        }
        let name_start = self.i;
        while matches!(self.at(self.i), b'.' | b':' | b'-')
            || is_ident(self.at(self.i))
            || self.at(self.i) == b'$'
        {
            self.i += 1;
        }
        if self.i == name_start
            || !(self.s[name_start].is_ascii_alphabetic()
                || self.s[name_start] == b'_'
                || self.s[name_start] == b'$')
        {
            return false;
        }
        loop {
            let c = self.at(self.i);
            match c {
                0 => return false,
                b' ' | b'\t' | b'\n' | b'\r' | b'=' => self.i += 1,
                b'/' if self.c(1) == b'>' => {
                    self.i += 2;
                    return true;
                }
                b'/' if self.c(1) == b'/' => self.line_comment(),
                b'/' if self.c(1) == b'*' => self.block_comment(b"/*", b"*/", false),
                b'>' => {
                    self.i += 1;
                    return self.jsx_children();
                }
                b'{' => {
                    self.i += 1;
                    if !self.code(Stop::Brace) {
                        return false;
                    }
                }
                b'"' | b'\'' => self.quoted(c, false, true),
                b'<' => {
                    if !self.jsx_element() {
                        return false;
                    }
                }
                _ if is_ident(c) || c == b'$' => {
                    while is_ident(self.at(self.i))
                        || matches!(self.at(self.i), b'$' | b'-' | b':' | b'.')
                    {
                        self.i += 1;
                    }
                }
                _ => return false,
            }
        }
    }

    fn jsx_children(&mut self) -> bool {
        loop {
            match self.at(self.i) {
                0 if self.i >= self.s.len() => return false,
                b'{' => {
                    self.i += 1;
                    if !self.code(Stop::Brace) {
                        return false;
                    }
                }
                b'<' if self.c(1) == b'/' => {
                    while self.i < self.s.len() && self.s[self.i] != b'>' {
                        self.i += 1;
                    }
                    if self.i >= self.s.len() {
                        return false;
                    }
                    self.i += 1;
                    return true;
                }
                b'<' => {
                    if !self.jsx_element() {
                        return false;
                    }
                }
                _ => self.i += 1,
            }
        }
    }

    fn heredoc_tag(&mut self) -> Option<(Vec<u8>, usize)> {
        let mut k = self.i;
        let q = self.at(k);
        if q == b'\'' || q == b'"' || q == b'`' {
            let st = k + 1;
            k = st;
            while k < self.s.len() && self.s[k] != q && self.s[k] != b'\n' {
                k += 1;
            }
            if self.at(k) != q || k == st {
                return None;
            }
            return Some((self.s[st..k].to_vec(), k + 1));
        }
        if q == b'\\' {
            k += 1;
        }
        let st = k;
        while is_ident(self.at(k)) {
            k += 1;
        }
        if k == st {
            return None;
        }
        Some((self.s[st..k].to_vec(), k))
    }

    fn skip_heredoc_bodies(&mut self) {
        let docs = std::mem::take(&mut self.pending);
        for d in docs {
            loop {
                if self.i >= self.s.len() {
                    return;
                }
                let e = self.eol(self.i);
                let mut line = &self.s[self.i..e];
                if line.last() == Some(&b'\r') {
                    line = &line[..line.len() - 1];
                }
                let t: &[u8] = if d.indented {
                    let n = line
                        .iter()
                        .take_while(|c| **c == b' ' || **c == b'\t')
                        .count();
                    &line[n..]
                } else if d.tabs {
                    let n = line.iter().take_while(|c| **c == b'\t').count();
                    &line[n..]
                } else {
                    line
                };
                self.i = (e + 1).min(self.s.len());
                if t == d.tag.as_slice() {
                    break;
                }
            }
        }
    }

    fn immediate_heredoc(&mut self, tag: &[u8], php: bool) {
        let mut k = self.eol(self.i);
        while k < self.s.len() {
            let ls = k + 1;
            let e = self.eol(ls);
            let line = &self.s[ls..e];
            let n = line
                .iter()
                .take_while(|c| **c == b' ' || **c == b'\t')
                .count();
            let t = &line[n..];
            let hit = if php {
                t.starts_with(tag) && !t.get(tag.len()).is_some_and(|c| is_ident(*c))
            } else {
                let mut t = t;
                while t.last().is_some_and(u8::is_ascii_whitespace) {
                    t = &t[..t.len() - 1];
                }
                t == tag
            };
            if hit {
                self.i = ls + n + tag.len();
                self.prev = Prev::Value;
                return;
            }
            k = e;
        }
        self.i = self.s.len();
    }

    fn lua_long(&mut self, k: usize) -> Option<usize> {
        if self.at(k) != b'[' {
            return None;
        }
        let eq = self.run_of(k + 1, b'=');
        if self.at(k + 1 + eq) != b'[' {
            return None;
        }
        let mut close = vec![b']'];
        close.extend(std::iter::repeat_n(b'=', eq));
        close.push(b']');
        let body = k + 2 + eq;
        let end = self.s[body..]
            .windows(close.len())
            .position(|w| w == close.as_slice())
            .map_or(self.s.len(), |p| body + p + close.len());
        Some(end)
    }

    fn bash_dq(&mut self) {
        self.i += 1;
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'\\' => self.i += 2,
                b'"' => {
                    self.i += 1;
                    break;
                }
                b'$' if self.c(1) == b'(' => {
                    self.i += 2;
                    self.code(Stop::Paren);
                }
                b'$' if self.c(1) == b'{' => self.bash_param(),
                b'`' => self.quoted(b'`', true, true),
                _ => self.i += 1,
            }
        }
        self.i = self.i.min(self.s.len());
        self.prev = Prev::Value;
    }

    fn bash_param(&mut self) {
        self.i += 2;
        let mut depth = 1;
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'\\' => self.i += 2,
                b'{' => {
                    depth += 1;
                    self.i += 1;
                }
                b'}' => {
                    self.i += 1;
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                b'"' => self.bash_dq(),
                b'\'' => self.quoted(b'\'', false, true),
                b'$' if self.c(1) == b'(' => {
                    self.i += 2;
                    self.code(Stop::Paren);
                }
                _ => self.i += 1,
            }
        }
        self.i = self.i.min(self.s.len());
    }

    fn ruby_percent(&mut self) -> bool {
        let mut k = self.i + 1;
        let has_type = matches!(
            self.at(k),
            b'q' | b'Q' | b'w' | b'W' | b'i' | b'I' | b'r' | b's' | b'x'
        );
        if has_type {
            k += 1;
        }
        let open = self.at(k);
        if open == 0 || open.is_ascii_alphanumeric() || open.is_ascii_whitespace() {
            return false;
        }
        let spaced = self.i > 0 && matches!(self.s[self.i - 1], b' ' | b'\t' | b'(' | b',');
        let command_arg = spaced && matches!(self.prev, Prev::Word(..));
        if !has_type && (!(self.regex_allowed() || command_arg) || open == b'=') {
            return false;
        }
        let close = match open {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            b'<' => b'>',
            c => c,
        };
        self.i = k + 1;
        let mut depth = 1;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c == b'\\' {
                self.i += 2;
                continue;
            }
            if c == b'#' && self.c(1) == b'{' {
                self.i += 2;
                self.code(Stop::Brace);
                continue;
            }
            if c == close && close != open {
                depth -= 1;
            } else if c == close {
                depth = 0;
            } else if c == open {
                depth += 1;
            }
            self.i += 1;
            if depth == 0 {
                break;
            }
        }
        self.i = self.i.min(self.s.len());
        self.prev = Prev::Value;
        true
    }

    fn py_string(&mut self) {
        let mut k = self.i;
        while self.at(k) != b'\'' && self.at(k) != b'"' {
            k += 1;
        }
        let prefix = &self.s[self.i..k];
        let fmt = prefix
            .iter()
            .any(|c| matches!(c, b'f' | b'F' | b't' | b'T'));
        let q = self.s[k];
        let triple = self.at(k + 1) == q && self.at(k + 2) == q;
        self.i = k + if triple { 3 } else { 1 };
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c == b'\\' {
                self.i += if fmt && self.c(1) == b'{' { 1 } else { 2 };
                continue;
            }
            if c == q && (!triple || (self.c(1) == q && self.c(2) == q)) {
                self.i += if triple { 3 } else { 1 };
                break;
            }
            if c == b'\n' && !triple {
                break;
            }
            if fmt && c == b'{' {
                if self.c(1) == b'{' {
                    self.i += 2;
                } else {
                    self.i += 1;
                    self.py_hole();
                }
                continue;
            }
            self.i += 1;
        }
        self.i = self.i.min(self.s.len());
        self.prev = Prev::Value;
    }

    fn py_hole(&mut self) {
        self.code(Stop::PyHole);
        if self.at(self.i) == b'}' {
            self.i += 1;
            return;
        }
        if self.at(self.i) == b'!' {
            self.i += 1;
            while is_ident(self.at(self.i)) {
                self.i += 1;
            }
        }
        if self.at(self.i) == b':' {
            self.i += 1;
            while self.i < self.s.len() {
                match self.s[self.i] {
                    b'}' => {
                        self.i += 1;
                        return;
                    }
                    b'{' => {
                        self.i += 1;
                        self.py_hole();
                    }
                    b'\n' => return,
                    _ => self.i += 1,
                }
            }
        }
        if self.at(self.i) == b'}' {
            self.i += 1;
        }
    }

    fn py_string_start(&self, k: usize) -> bool {
        let mut j = k;
        while matches!(
            self.at(j),
            b'r' | b'R' | b'b' | b'B' | b'u' | b'U' | b'f' | b'F' | b't' | b'T'
        ) && j - k < 3
        {
            j += 1;
        }
        matches!(self.at(j), b'\'' | b'"') && (j == k || !is_ident(self.at(j)))
    }

    fn py_statement_string(&mut self) {
        let start = self.i;
        let mut end;
        loop {
            self.py_string();
            end = self.i;
            let mut k = self.i;
            loop {
                match self.at(k) {
                    b' ' | b'\t' => k += 1,
                    b'\\' if self.at(k + 1) == b'\n' => k += 2,
                    b'\\' if self.at(k + 1) == b'\r' && self.at(k + 2) == b'\n' => k += 3,
                    _ => break,
                }
            }
            if self.py_string_start(k) {
                self.i = k;
                continue;
            }
            break;
        }
        let mut k = self.i;
        while matches!(self.at(k), b' ' | b'\t') {
            k += 1;
        }
        if k >= self.s.len() || matches!(self.s[k], b'\n' | b'\r' | b';' | b'#') {
            self.push(start, end, true);
        }
    }

    fn code(&mut self, stop: Stop) -> bool {
        let top = stop == Stop::Eof;
        let mut depth: i32 = 0;
        if !top {
            self.prev = Prev::Op;
        }
        let mut last = usize::MAX;
        while self.i < self.s.len() {
            if self.i == last {
                self.i += 1;
                continue;
            }
            last = self.i;
            let c = self.s[self.i];
            let c1 = self.c(1);
            if c == b'\n' {
                self.newline(top);
                continue;
            }
            if c == b' ' || c == b'\t' || c == b'\r' || c == 0x0c {
                self.i += 1;
                continue;
            }
            if self.at_stop(stop, depth, c, c1) {
                return true;
            }
            match self.comment(c, c1) {
                Flow::Next => continue,
                Flow::Exit => return false,
                Flow::Pass => {}
            }
            if self.lang == Lang::Python && self.python_string(c, top) {
                continue;
            }
            if self.word(c, top) {
                continue;
            }
            if top && self.lang == Lang::Python && self.py_top(c, c1) {
                continue;
            }
            if self.quote_token(c, c1) || self.heredoc_token(c, c1) || self.operand_token(c, c1) {
                continue;
            }
            self.literal_token(c, stop, &mut depth);
        }
        false
    }

    fn newline(&mut self, top: bool) {
        self.i += 1;
        if !self.pending.is_empty() {
            self.skip_heredoc_bodies();
        }
        if self.lang == Lang::Ruby {
            self.prev = Prev::Op;
        }
        if self.lang == Lang::Python && top && self.py_depth == 0 {
            self.py_start = true;
            self.py_compound = false;
            self.py_colon = false;
        }
    }

    fn at_stop(&mut self, stop: Stop, depth: i32, c: u8, c1: u8) -> bool {
        if depth != 0 {
            return false;
        }
        match stop {
            Stop::Brace if c == b'}' => {
                self.i += 1;
                self.prev = Prev::Value;
                true
            }
            Stop::Paren if c == b')' => {
                self.i += 1;
                self.prev = Prev::Value;
                true
            }
            Stop::PyHole => c == b'}' || (c == b':' && c1 != b'=') || (c == b'!' && c1 != b'='),
            _ => false,
        }
    }

    fn comment(&mut self, c: u8, c1: u8) -> Flow {
        let lang = self.lang;
        let slash = matches!(
            lang,
            Lang::C
                | Lang::Cpp
                | Lang::CSharp
                | Lang::Java
                | Lang::JavaScript
                | Lang::TypeScript
                | Lang::Tsx
                | Lang::Kotlin
                | Lang::Scala
                | Lang::Swift
                | Lang::Go
                | Lang::Rust
                | Lang::Hcl
                | Lang::Php
        );
        if lang == Lang::Php && c == b'?' && c1 == b'>' {
            self.i += 2;
            return Flow::Exit;
        }
        if slash && c == b'/' && c1 == b'/' {
            self.line_comment();
            return Flow::Next;
        }
        if (slash || lang == Lang::Css) && c == b'/' && c1 == b'*' {
            let nested = matches!(lang, Lang::Rust | Lang::Kotlin | Lang::Scala | Lang::Swift);
            self.block_comment(b"/*", b"*/", nested);
            return Flow::Next;
        }
        if c == b'#' && self.hash_comment(c1) {
            self.line_comment();
            return Flow::Next;
        }
        if lang == Lang::Lua && c == b'-' && c1 == b'-' {
            let start = self.i;
            if let Some(end) = self.lua_long(self.i + 2) {
                self.i = end;
                self.push(start, end, false);
            } else {
                self.line_comment();
            }
            return Flow::Next;
        }
        if lang == Lang::Ruby && self.at_line_start() {
            return self.ruby_line_start();
        }
        Flow::Pass
    }

    fn hash_comment(&self, c1: u8) -> bool {
        match self.lang {
            Lang::Python | Lang::Ruby | Lang::Toml | Lang::Hcl => true,
            Lang::Php => c1 != b'[',
            Lang::Bash => {
                self.i == 0
                    || matches!(
                        self.s[self.i - 1],
                        b' ' | b'\t' | b'\n' | b'\r' | b';' | b'&' | b'|' | b'('
                    )
            }
            _ => false,
        }
    }

    fn ruby_line_start(&mut self) -> Flow {
        if self.starts(b"=begin") && !is_ident(self.c(6)) {
            let start = self.i;
            let mut k = self.eol(self.i);
            let mut end = self.s.len();
            while k < self.s.len() {
                let ls = k + 1;
                if self.s[ls..].starts_with(b"=end") && !self.at(ls + 4).is_ascii_alphanumeric() {
                    end = self.eol(ls);
                    break;
                }
                k = self.eol(ls);
            }
            self.i = end;
            self.push(start, end, false);
            return Flow::Next;
        }
        if self.starts(b"__END__") && matches!(self.c(7), 0 | b'\n' | b'\r') {
            self.i = self.s.len();
            return Flow::Next;
        }
        Flow::Pass
    }

    fn python_string(&mut self, c: u8, top: bool) -> bool {
        if !(c == b'"' || c == b'\'' || (self.py_string_start(self.i) && is_ident(c))) {
            return false;
        }
        if top && self.py_start {
            self.py_start = false;
            self.py_statement_string();
        } else {
            self.py_string();
        }
        if top {
            self.py_start = false;
        }
        true
    }

    fn word(&mut self, c: u8, top: bool) -> bool {
        let lang = self.lang;
        let js = matches!(lang, Lang::JavaScript | Lang::TypeScript | Lang::Tsx);
        if !(is_ident(c) || (c == b'$' && (js || lang == Lang::Php))) {
            return false;
        }
        let st = self.i;
        let num = c.is_ascii_digit();
        self.i += 1;
        while self.i < self.s.len() {
            let x = self.s[self.i];
            let in_number = num
                && (x == b'.'
                    || (x == b'\'' && matches!(lang, Lang::C | Lang::Cpp))
                    || ((x == b'+' || x == b'-')
                        && matches!(self.s[self.i - 1], b'e' | b'E' | b'p' | b'P')
                        && !self.s[st..self.i].starts_with(b"0x")));
            if is_ident(x) || (x == b'$' && js) || in_number {
                self.i += 1;
            } else {
                break;
            }
        }
        if lang == Lang::Ruby
            && matches!(self.at(self.i), b'?' | b'!')
            && self.at(self.i + 1) != b'='
        {
            self.i += 1;
        }
        let w = &self.s[st..self.i];
        let nx = self.at(self.i);
        if top && lang == Lang::Python && self.py_start {
            self.py_compound = PY_COMPOUND.contains(&w);
            self.py_start = false;
        }
        self.prev = Prev::Word(st, self.i);
        if !num {
            self.string_prefix(w, nx);
        }
        true
    }

    fn py_top(&mut self, c: u8, c1: u8) -> bool {
        if self.py_start && c != b'\\' {
            self.py_start = false;
        }
        match c {
            b'(' | b'[' | b'{' => self.py_depth += 1,
            b')' | b']' | b'}' => self.py_depth = (self.py_depth - 1).max(0),
            b';' if self.py_depth == 0 => {
                self.i += 1;
                self.py_start = true;
                return true;
            }
            b':' if self.py_depth == 0 && self.py_compound && !self.py_colon && c1 != b'=' => {
                self.i += 1;
                self.py_colon = true;
                self.py_start = true;
                return true;
            }
            b'\\' if c1 == b'\n' || (c1 == b'\r' && self.c(2) == b'\n') => {
                self.i += if c1 == b'\n' { 2 } else { 3 };
                return true;
            }
            _ => {}
        }
        false
    }

    fn quote_token(&mut self, c: u8, c1: u8) -> bool {
        let lang = self.lang;
        match (lang, c) {
            (_, b'"')
                if matches!(
                    lang,
                    Lang::Java | Lang::Kotlin | Lang::Swift | Lang::Scala | Lang::CSharp
                ) && c1 == b'"'
                    && self.c(2) == b'"' =>
            {
                match lang {
                    Lang::Kotlin => self.template(b'"', b"${", false, true, 3),
                    Lang::Swift => self.template(b'"', b"", true, true, 3),
                    Lang::CSharp => {
                        let n = self.run_of(self.i, b'"');
                        self.i += n;
                        self.until_run(b'"', n, false);
                    }
                    Lang::Scala => {
                        self.i += 3;
                        self.until_run(b'"', 3, false);
                    }
                    _ => {
                        self.i += 3;
                        self.until_run(b'"', 3, true);
                    }
                }
            }
            (Lang::Toml, b'"' | b'\'') if c1 == c && self.c(2) == c => {
                self.i += 3;
                self.until_run(c, 3, c == b'"');
            }
            (Lang::Toml, b'\'') => self.quoted(b'\'', false, false),
            (Lang::Kotlin | Lang::Hcl, b'"') => self.template(b'"', b"${", true, false, 1),
            (Lang::Swift, b'"') => self.template(b'"', b"", true, false, 1),
            (Lang::JavaScript | Lang::TypeScript | Lang::Tsx, b'`') => {
                self.template(b'`', b"${", true, true, 1);
            }
            (Lang::Ruby, b'"' | b'`') => self.template(c, b"#{", true, true, 1),
            (Lang::Bash, b'"') => self.bash_dq(),
            (Lang::Bash, b'\'') => self.quoted(b'\'', false, true),
            (Lang::Bash, b'`') => self.quoted(b'`', true, true),
            (Lang::Bash, b'\\') => self.i += 2,
            (Lang::Bash, b'$') => match c1 {
                b'\'' => {
                    self.i += 1;
                    self.quoted(b'\'', true, true);
                }
                b'"' => {
                    self.i += 1;
                    self.bash_dq();
                }
                b'{' => self.bash_param(),
                b'(' => {
                    self.i += 1;
                }
                0 => self.i += 1,
                _ => self.i += 2,
            },
            _ => return false,
        }
        true
    }

    fn heredoc_token(&mut self, c: u8, c1: u8) -> bool {
        let lang = self.lang;
        match (lang, c) {
            (Lang::Bash, b'<') if c1 == b'<' && self.c(2) != b'<' => {
                let save = self.i;
                self.i += 2;
                let dash = self.at(self.i) == b'-';
                if dash {
                    self.i += 1;
                }
                while matches!(self.at(self.i), b' ' | b'\t') {
                    self.i += 1;
                }
                match self.heredoc_tag() {
                    Some((tag, k)) => {
                        self.pending.push(Heredoc {
                            tag,
                            indented: false,
                            tabs: dash,
                        });
                        self.i = k;
                    }
                    None => self.i = save + 2,
                }
            }
            (Lang::Ruby, b'<')
                if c1 == b'<'
                    && matches!(self.c(2), b'~' | b'-' | b'"' | b'\'' | b'`' | b'A'..=b'Z' | b'a'..=b'z' | b'_') =>
            {
                let spaced_before =
                    self.i > 0 && matches!(self.s[self.i - 1], b' ' | b'\t' | b'(' | b',' | b'=');
                let operand =
                    self.regex_allowed() || (spaced_before && matches!(self.prev, Prev::Word(..)));
                let save = self.i;
                self.i += 2;
                let mode = self.at(self.i);
                let (indented, tabs) = (mode == b'~' || mode == b'-', false);
                if mode == b'~' || mode == b'-' {
                    self.i += 1;
                }
                if let (true, Some((tag, k))) = (operand, self.heredoc_tag()) {
                    self.pending.push(Heredoc {
                        tag,
                        indented,
                        tabs,
                    });
                    self.i = k;
                    self.prev = Prev::Value;
                } else {
                    self.i = save + 2;
                    self.prev = Prev::Op;
                }
            }
            (Lang::Php, b'<') if self.starts(b"<<<") => {
                self.i += 3;
                while matches!(self.at(self.i), b' ' | b'\t') {
                    self.i += 1;
                }
                if let Some((tag, k)) = self.heredoc_tag() {
                    self.i = k;
                    self.immediate_heredoc(&tag, true);
                }
            }
            (Lang::Hcl, b'<') if c1 == b'<' => {
                self.i += 2;
                if self.at(self.i) == b'-' {
                    self.i += 1;
                }
                match self.heredoc_tag() {
                    Some((tag, k)) if self.at(k) == b'\n' || self.at(k) == b'\r' => {
                        self.i = k;
                        self.immediate_heredoc(&tag, false);
                    }
                    _ => {}
                }
            }
            _ => return false,
        }
        true
    }

    fn operand_token(&mut self, c: u8, c1: u8) -> bool {
        let lang = self.lang;
        let js = matches!(lang, Lang::JavaScript | Lang::TypeScript | Lang::Tsx);
        let jsx = matches!(lang, Lang::JavaScript | Lang::Tsx);
        match (lang, c) {
            (Lang::Ruby, b':')
                if c1 != b':'
                    && matches!(
                        c1,
                        b'/' | b'*'
                            | b'+'
                            | b'-'
                            | b'%'
                            | b'<'
                            | b'>'
                            | b'='
                            | b'!'
                            | b'~'
                            | b'^'
                            | b'&'
                            | b'|'
                            | b'['
                    ) =>
            {
                self.i += 1;
                self.ruby_operator_name();
            }
            (Lang::Ruby, _)
                if matches!(self.prev, Prev::Word(a, b) if &self.s[a..b] == b"def")
                    && matches!(
                        c,
                        b'/' | b'*'
                            | b'+'
                            | b'-'
                            | b'%'
                            | b'<'
                            | b'>'
                            | b'='
                            | b'!'
                            | b'~'
                            | b'^'
                            | b'&'
                            | b'|'
                            | b'['
                            | b'`'
                    ) =>
            {
                self.ruby_operator_name();
            }
            (Lang::Ruby, b'%') => {
                if !self.ruby_percent() {
                    self.i += 1;
                    self.prev = Prev::Op;
                }
            }
            (Lang::Ruby, b'?')
                if self.regex_allowed()
                    && c1 != 0
                    && !c1.is_ascii_whitespace()
                    && !is_ident(self.at(self.i + 1 + utf8_len(c1))) =>
            {
                self.i += 1 + utf8_len(c1);
                if c1 == b'\\' {
                    self.i += 1;
                }
                self.prev = Prev::Value;
            }
            (Lang::Ruby, b'$') if c1 != 0 && !is_ident(c1) && c1 != b'{' => {
                self.i += 2;
                self.prev = Prev::Value;
            }
            (Lang::Ruby, b'/') if self.regex_allowed() => {
                if !self.regex() {
                    self.i += 1;
                    self.prev = Prev::Op;
                }
            }
            (_, b'/') if js && self.regex_allowed() => {
                if !self.regex() {
                    self.i += 1;
                    self.prev = Prev::Op;
                }
            }
            (_, b'<')
                if jsx
                    && self.regex_allowed()
                    && (c1 == b'>' || c1.is_ascii_alphabetic() || c1 == b'_' || c1 == b'$') =>
            {
                if !self.jsx() {
                    self.i += 1;
                    self.prev = Prev::Op;
                }
            }
            (Lang::Lua, b'[') if self.lua_long(self.i).is_some() => {
                self.i = self.lua_long(self.i).unwrap_or(self.s.len());
                self.prev = Prev::Value;
            }
            _ => return false,
        }
        true
    }

    fn literal_token(&mut self, c: u8, stop: Stop, depth: &mut i32) {
        let lang = self.lang;
        match (lang, c) {
            (Lang::Swift, b'#') => {
                let n = self.run_of(self.i, b'#');
                if self.at(self.i + n) == b'"' {
                    let triple = self.at(self.i + n + 1) == b'"' && self.at(self.i + n + 2) == b'"';
                    let mut close = vec![b'"'];
                    if triple {
                        close = vec![b'"', b'"', b'"'];
                    }
                    close.extend(std::iter::repeat_n(b'#', n));
                    let body = self.i + n + close.len() - n;
                    self.i = self.s[body..]
                        .windows(close.len())
                        .position(|w| w == close.as_slice())
                        .map_or(self.s.len(), |p| body + p + close.len());
                    self.prev = Prev::Value;
                } else {
                    self.i += n;
                }
            }
            (Lang::CSharp, b'$' | b'@') => {
                let mut k = self.i;
                let mut dollars = 0;
                let mut at = false;
                while matches!(self.at(k), b'$' | b'@') {
                    if self.at(k) == b'$' {
                        dollars += 1;
                    } else {
                        at = true;
                    }
                    k += 1;
                }
                if self.at(k) != b'"' {
                    self.i += 1;
                    return;
                }
                self.i = k;
                let n = self.run_of(k, b'"');
                if at {
                    self.doubled_quote(b'"', dollars > 0);
                } else if n >= 3 {
                    self.i += n;
                    self.until_run(b'"', n, false);
                } else if dollars > 0 {
                    self.cs_interp();
                } else {
                    self.quoted(b'"', true, false);
                }
            }
            (Lang::Lua, b'"' | b'\'') => self.quoted(c, true, false),
            (Lang::Css, b'"' | b'\'') | (Lang::Php, b'"' | b'\'' | b'`') => {
                self.quoted(c, true, true);
            }
            (Lang::Ruby, b'\'') => self.quoted(b'\'', true, true),
            (Lang::Go, b'`') => self.quoted(b'`', false, true),
            (Lang::Kotlin | Lang::Scala | Lang::Swift, b'`') => self.quoted(b'`', false, false),
            (
                Lang::Rust
                | Lang::C
                | Lang::Cpp
                | Lang::Java
                | Lang::Kotlin
                | Lang::Scala
                | Lang::Go
                | Lang::CSharp,
                b'\'',
            ) => self.char_or_tick(),
            (_, b'"') if lang != Lang::Python => self.quoted(b'"', true, false),
            (Lang::JavaScript | Lang::TypeScript | Lang::Tsx | Lang::Hcl, b'\'') => {
                self.quoted(b'\'', true, false);
            }
            _ => {
                match c {
                    b'{' if stop == Stop::Brace => *depth += 1,
                    b'}' if stop == Stop::Brace => *depth -= 1,
                    b'(' if stop == Stop::Paren => *depth += 1,
                    b')' if stop == Stop::Paren => *depth -= 1,
                    b'(' | b'[' | b'{' if stop == Stop::PyHole => *depth += 1,
                    b')' | b']' | b'}' if stop == Stop::PyHole => *depth -= 1,
                    _ => {}
                }
                self.prev = if matches!(c, b')' | b']' | b'}') {
                    Prev::Value
                } else {
                    Prev::Op
                };
                self.i += 1;
            }
        }
    }

    fn ruby_operator_name(&mut self) {
        while matches!(
            self.at(self.i),
            b'/' | b'*'
                | b'+'
                | b'-'
                | b'%'
                | b'<'
                | b'>'
                | b'='
                | b'!'
                | b'~'
                | b'^'
                | b'&'
                | b'|'
                | b'['
                | b']'
                | b'`'
                | b'@'
        ) {
            self.i += 1;
        }
        self.prev = Prev::Value;
    }

    fn cs_interp(&mut self) {
        self.i += 1;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c == b'\\' {
                self.i += 2;
            } else if c == b'"' {
                self.i += 1;
                break;
            } else if c == b'\n' {
                break;
            } else if c == b'{' && self.c(1) == b'{' {
                self.i += 2;
            } else if c == b'{' {
                self.i += 1;
                self.code(Stop::Brace);
            } else {
                self.i += 1;
            }
        }
        self.i = self.i.min(self.s.len());
        self.prev = Prev::Value;
    }

    fn string_prefix(&mut self, w: &[u8], nx: u8) -> bool {
        match self.lang {
            Lang::Rust => {
                if matches!(w, b"r" | b"br" | b"cr")
                    && (nx == b'"'
                        || (nx == b'#' && {
                            let n = self.run_of(self.i, b'#');
                            self.at(self.i + n) == b'"'
                        }))
                {
                    let n = self.run_of(self.i, b'#');
                    let body = self.i + n + 1;
                    let mut close = vec![b'"'];
                    close.extend(std::iter::repeat_n(b'#', n));
                    self.i = self.s[body..]
                        .windows(close.len())
                        .position(|x| x == close.as_slice())
                        .map_or(self.s.len(), |p| body + p + close.len());
                    self.prev = Prev::Value;
                    return true;
                }
                if matches!(w, b"b" | b"c") && nx == b'"' {
                    self.quoted(b'"', true, true);
                    return true;
                }
                if w == b"b" && nx == b'\'' {
                    self.char_or_tick();
                    return true;
                }
                false
            }
            Lang::C | Lang::Cpp => {
                if nx == b'"'
                    && matches!(w, b"R" | b"u8R" | b"uR" | b"UR" | b"LR")
                    && self.lang == Lang::Cpp
                {
                    let st = self.i + 1;
                    let mut k = st;
                    while k < self.s.len() && self.s[k] != b'(' && self.s[k] != b'\n' && k - st < 16
                    {
                        k += 1;
                    }
                    if self.at(k) == b'(' {
                        let mut close = vec![b')'];
                        close.extend_from_slice(&self.s[st..k]);
                        close.push(b'"');
                        let body = k + 1;
                        self.i = self.s[body..]
                            .windows(close.len())
                            .position(|x| x == close.as_slice())
                            .map_or(self.s.len(), |p| body + p + close.len());
                        self.prev = Prev::Value;
                        return true;
                    }
                    return false;
                }
                if matches!(w, b"u8" | b"u" | b"U" | b"L") && nx == b'\'' {
                    self.char_or_tick();
                    return true;
                }
                false
            }
            Lang::Scala if nx == b'"' => {
                if self.c(1) == b'"' && self.c(2) == b'"' {
                    self.template(b'"', b"${", false, true, 3);
                } else {
                    self.template(b'"', b"${", true, false, 1);
                }
                true
            }
            _ => false,
        }
    }

    fn php_text(&mut self) {
        while self.i < self.s.len() {
            if self.starts_ci(b"<?php") {
                self.i += 5;
            } else if self.starts(b"<?=") {
                self.i += 3;
            } else if self.starts(b"<?") && self.c(2).is_ascii_whitespace() {
                self.i += 2;
            } else {
                self.i += 1;
                continue;
            }
            self.prev = Prev::Op;
            self.code(Stop::Eof);
        }
    }

    fn skip_tag(&mut self) {
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'>' => {
                    self.i += 1;
                    return;
                }
                b'"' | b'\'' => {
                    let q = self.s[self.i];
                    self.i += 1;
                    while self.i < self.s.len() && self.s[self.i] != q {
                        self.i += 1;
                    }
                    self.i += 1;
                }
                _ => self.i += 1,
            }
        }
        self.i = self.i.min(self.s.len());
    }

    fn html(&mut self) {
        while self.i < self.s.len() {
            if self.s[self.i] != b'<' {
                self.i += 1;
                continue;
            }
            if self.starts(b"<!--") {
                let start = self.i;
                let end = self.s[self.i + 4..]
                    .windows(3)
                    .position(|w| w == b"-->")
                    .map_or(self.s.len(), |p| self.i + 4 + p + 3);
                self.i = end;
                self.push(start, end, false);
                continue;
            }
            let raw = [&b"script"[..], &b"style"[..]].into_iter().find(|t| {
                self.s.len() > self.i + 1 + t.len()
                    && self.s[self.i + 1..self.i + 1 + t.len()].eq_ignore_ascii_case(t)
                    && matches!(
                        self.s[self.i + 1 + t.len()],
                        b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/'
                    )
            });
            let c1 = self.c(1);
            if c1.is_ascii_alphabetic() || c1 == b'/' || c1 == b'!' || c1 == b'?' {
                self.skip_tag();
            } else {
                self.i += 1;
                continue;
            }
            if let Some(t) = raw {
                let mut close = b"</".to_vec();
                close.extend_from_slice(t);
                while self.i < self.s.len() && !self.starts_ci(&close) {
                    self.i += 1;
                }
            }
        }
    }

    fn yaml(&mut self) {
        let src = self.s;
        let mut line_start = true;
        let mut indent = 0usize;
        let mut prev: u8 = 0;
        let mut block: Option<usize> = None;
        while self.i < src.len() {
            if line_start {
                line_start = false;
                let ls = self.i;
                let mut k = ls;
                while self.at(k) == b' ' {
                    k += 1;
                }
                indent = k - ls;
                let blank = matches!(self.at(k), b'\n' | b'\r' | 0);
                if let Some(p) = block {
                    if blank || indent > p {
                        self.i = (self.eol(ls) + 1).min(src.len());
                        line_start = true;
                        continue;
                    }
                    block = None;
                }
                self.i = k;
                prev = 0;
                continue;
            }
            let c = src[self.i];
            match c {
                b'\n' => {
                    self.i += 1;
                    line_start = true;
                }
                b' ' | b'\t' | b'\r' => self.i += 1,
                b'#' if prev == 0 || matches!(src[self.i - 1], b' ' | b'\t') => self.line_comment(),
                b'\'' | b'"' if matches!(prev, 0 | b':' | b'-' | b'[' | b'{' | b',' | b'?') => {
                    if c == b'\'' {
                        self.i += 1;
                        while self.i < src.len() {
                            if src[self.i] == b'\'' && self.c(1) == b'\'' {
                                self.i += 2;
                            } else if src[self.i] == b'\'' {
                                self.i += 1;
                                break;
                            } else {
                                self.i += 1;
                            }
                        }
                    } else {
                        self.quoted(b'"', true, true);
                    }
                    self.i = self.i.min(src.len());
                    prev = b'q';
                }
                b'|' | b'>'
                    if matches!(prev, b':' | b'-' | b'?')
                        || (prev == 0 && self.i > 0 && src[self.i - 1] == b' ') =>
                {
                    let mut k = self.i + 1;
                    while matches!(self.at(k), b'0'..=b'9' | b'+' | b'-') {
                        k += 1;
                    }
                    let mut j = k;
                    while matches!(self.at(j), b' ' | b'\t') {
                        j += 1;
                    }
                    if matches!(self.at(j), b'\n' | b'\r' | 0) || (self.at(j) == b'#' && j > k) {
                        let ls = src[..self.i]
                            .iter()
                            .rposition(|&x| x == b'\n')
                            .map_or(0, |p| p + 1);
                        let line = &src[ls..self.i];
                        let parent = if prev == b'-' {
                            line.iter().rposition(|&x| x == b'-').unwrap_or(indent)
                        } else {
                            let mut p = indent;
                            while line.get(p) == Some(&b'-')
                                && matches!(line.get(p + 1), Some(b' '))
                            {
                                p += 2;
                                while line.get(p) == Some(&b' ') {
                                    p += 1;
                                }
                            }
                            p
                        };
                        block = Some(parent);
                        self.i = k;
                        prev = b'|';
                    } else {
                        self.i += 1;
                        prev = c;
                    }
                }
                _ => {
                    prev = c;
                    self.i += 1;
                }
            }
        }
    }
}
