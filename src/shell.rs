#[derive(Clone, Debug, Default)]
pub struct Word {
    pub text: String,
    pub quoted: bool,
}

#[derive(Debug, Default)]
pub struct Simple {
    pub words: Vec<Word>,
    pub writes: Vec<Word>,
    pub input: Vec<String>,
    id: usize,
}

#[derive(Debug, Default)]
pub struct Script {
    pub pipelines: Vec<Vec<Simple>>,
    pub nested: Vec<String>,
}

#[derive(Debug)]
struct Pending {
    tag: Vec<u8>,
    tabs: bool,
    expand: bool,
    id: usize,
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    nested: Vec<String>,
    pending: Vec<Pending>,
    bodies: Vec<(usize, String)>,
    next_id: usize,
    depth: usize,
}

const MAX_NESTING: usize = 64;

pub fn parse(src: &str) -> Option<Script> {
    let mut p = Parser::new(src.as_bytes());
    let mut pipelines = p.list(false)?;
    p.heredoc_bodies();
    for (id, body) in p.bodies {
        if let Some(cmd) = pipelines
            .iter_mut()
            .flatten()
            .find(|c: &&mut Simple| c.id == id)
        {
            cmd.input.push(body);
        }
    }
    Some(Script {
        pipelines,
        nested: p.nested,
    })
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn is_blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t')
}

impl<'a> Parser<'a> {
    fn new(s: &'a [u8]) -> Self {
        Parser {
            s,
            i: 0,
            nested: Vec::new(),
            pending: Vec::new(),
            bodies: Vec::new(),
            next_id: 0,
            depth: 0,
        }
    }

    fn peek(&self, k: usize) -> Option<u8> {
        self.s.get(self.i + k).copied()
    }

    fn simple(&mut self) -> Simple {
        self.next_id += 1;
        Simple {
            id: self.next_id,
            ..Simple::default()
        }
    }

    fn eol(&self) -> usize {
        self.s
            .get(self.i..)
            .and_then(|r| r.iter().position(|&c| c == b'\n'))
            .map_or(self.s.len(), |p| self.i + p)
    }

    fn blanks(&mut self) {
        loop {
            match (self.peek(0), self.peek(1)) {
                (Some(c), _) if is_blank(c) => self.i += 1,
                (Some(b'\\'), Some(b'\n')) => self.i += 2,
                _ => return,
            }
        }
    }

    fn flush(
        &mut self,
        cmd: &mut Simple,
        pipe: &mut Vec<Simple>,
        done: &mut Vec<Vec<Simple>>,
        close: bool,
    ) {
        let next = self.simple();
        let cmd = std::mem::replace(cmd, next);
        if !cmd.words.is_empty() || !cmd.writes.is_empty() || !cmd.input.is_empty() {
            pipe.push(cmd);
        }
        if close && !pipe.is_empty() {
            done.push(std::mem::take(pipe));
        }
    }

    fn list(&mut self, sub: bool) -> Option<Vec<Vec<Simple>>> {
        let mut done = Vec::new();
        let mut pipe = Vec::new();
        let mut cmd = self.simple();
        let mut depth = 0usize;
        loop {
            self.blanks();
            let Some(c) = self.peek(0) else {
                if sub {
                    return None;
                }
                break;
            };
            match c {
                b'\n' => {
                    self.i += 1;
                    self.flush(&mut cmd, &mut pipe, &mut done, true);
                    self.heredoc_bodies();
                }
                b'#' => self.i = self.eol(),
                b'&' if self.peek(1) == Some(b'>') => self.redirect(&mut cmd)?,
                b';' | b'&' => {
                    self.i += 1;
                    self.flush(&mut cmd, &mut pipe, &mut done, true);
                }
                b'|' => {
                    self.i += 1;
                    let close = self.peek(0) == Some(b'|');
                    if close || self.peek(0) == Some(b'&') {
                        self.i += 1;
                    }
                    self.flush(&mut cmd, &mut pipe, &mut done, close);
                }
                b'(' => {
                    self.i += 1;
                    depth += 1;
                    self.flush(&mut cmd, &mut pipe, &mut done, true);
                }
                b')' => {
                    self.i += 1;
                    self.flush(&mut cmd, &mut pipe, &mut done, true);
                    if depth == 0 {
                        if sub {
                            break;
                        }
                    } else {
                        depth -= 1;
                    }
                }
                b'<' | b'>' if self.peek(1) == Some(b'(') => {
                    let w = self.word()?;
                    cmd.words.push(w);
                }
                b'<' | b'>' => self.redirect(&mut cmd)?,
                b'0'..=b'9' if self.fd_redirect() => self.redirect(&mut cmd)?,
                _ => {
                    let w = self.word()?;
                    cmd.words.push(w);
                }
            }
        }
        self.flush(&mut cmd, &mut pipe, &mut done, true);
        Some(done)
    }

    fn fd_redirect(&self) -> bool {
        let rest = self.s.get(self.i..).unwrap_or_default();
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        matches!(rest.get(digits), Some(b'<' | b'>'))
    }

    fn redirect(&mut self, cmd: &mut Simple) -> Option<()> {
        while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        let rest = self.s.get(self.i..).unwrap_or_default();
        let ops: [(&[u8], u8); 12] = [
            (b"&>>", b'w'),
            (b"&>", b'w'),
            (b">>", b'w'),
            (b">|", b'w'),
            (b">&", b'd'),
            (b"<<<", b's'),
            (b"<<-", b't'),
            (b"<<", b'h'),
            (b"<>", b'w'),
            (b"<&", b'r'),
            (b">", b'w'),
            (b"<", b'r'),
        ];
        let (op, kind) = ops.iter().find(|(op, _)| rest.starts_with(op))?;
        self.i += op.len();
        self.blanks();
        let w = self.word()?;
        match kind {
            b'w' => cmd.writes.push(w),
            b'd' if !(w.text == "-" || w.text.bytes().all(|c| c.is_ascii_digit())) => {
                cmd.writes.push(w);
            }
            b's' => cmd.input.push(w.text),
            b'h' | b't' => self.pending.push(Pending {
                tag: w.text.into_bytes(),
                tabs: *kind == b't',
                expand: !w.quoted,
                id: cmd.id,
            }),
            _ => {}
        }
        Some(())
    }

    fn heredoc_bodies(&mut self) {
        for h in std::mem::take(&mut self.pending) {
            let mut body = Vec::new();
            while self.i < self.s.len() {
                let end = self.eol();
                let line = self.s.get(self.i..end).unwrap_or_default();
                self.i = (end + 1).min(self.s.len());
                let bare = if h.tabs {
                    let tabs = line.iter().take_while(|&&c| c == b'\t').count();
                    line.get(tabs..).unwrap_or_default()
                } else {
                    line
                };
                if bare == h.tag.as_slice() {
                    break;
                }
                body.extend_from_slice(line);
                body.push(b'\n');
            }
            if h.expand {
                self.expansions(&body);
            }
            self.bodies.push((h.id, text(&body)));
        }
    }

    fn expansions(&mut self, body: &[u8]) {
        let mut q = Parser::new(body);
        q.depth = self.depth;
        let mut scratch = Vec::new();
        while let Some(c) = q.peek(0) {
            let start = q.i;
            let ok = match c {
                b'\\' => {
                    q.i += 2;
                    Some(false)
                }
                b'$' => q.dollar(&mut scratch),
                b'`' => q.backtick(&mut scratch).map(|()| false),
                _ => {
                    q.i += 1;
                    Some(false)
                }
            };
            if ok.is_none() {
                q.nested.push(text(body.get(start..).unwrap_or_default()));
                break;
            }
        }
        self.nested.append(&mut q.nested);
    }

    fn word(&mut self) -> Option<Word> {
        let start = self.i;
        let mut buf = Vec::new();
        let mut quoted = false;
        while let Some(c) = self.peek(0) {
            match c {
                b'<' | b'>' if self.peek(1) == Some(b'(') => {
                    buf.extend_from_slice(&[c, b'(']);
                    self.i += 2;
                    let inner = self.sub()?;
                    buf.extend_from_slice(inner.as_bytes());
                    buf.push(b')');
                }
                b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'(' | b')' | b'<' | b'>' => break,
                b'\\' => {
                    if let Some(n) = self.peek(1).filter(|&n| n != b'\n') {
                        buf.push(n);
                        quoted = true;
                    }
                    self.i += 2;
                }
                b'\'' => {
                    self.i += 1;
                    let rest = self.s.get(self.i..).unwrap_or_default();
                    let end = rest.iter().position(|&c| c == b'\'')?;
                    buf.extend_from_slice(rest.get(..end).unwrap_or_default());
                    self.i += end + 1;
                    quoted = true;
                }
                b'"' => {
                    self.i += 1;
                    self.dquote(&mut buf)?;
                    quoted = true;
                }
                b'$' => quoted |= self.dollar(&mut buf)?,
                b'`' => self.backtick(&mut buf)?,
                _ => {
                    buf.push(c);
                    self.i += 1;
                }
            }
        }
        (self.i > start).then(|| Word {
            text: text(&buf),
            quoted,
        })
    }

    fn dquote(&mut self, buf: &mut Vec<u8>) -> Option<()> {
        loop {
            match self.peek(0)? {
                b'"' => {
                    self.i += 1;
                    return Some(());
                }
                b'\\' => match self.peek(1) {
                    Some(b'\n') => self.i += 2,
                    Some(n @ (b'$' | b'`' | b'"' | b'\\')) => {
                        buf.push(n);
                        self.i += 2;
                    }
                    _ => {
                        buf.push(b'\\');
                        self.i += 1;
                    }
                },
                b'$' => {
                    self.dollar(buf)?;
                }
                b'`' => self.backtick(buf)?,
                c => {
                    buf.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn dollar(&mut self, buf: &mut Vec<u8>) -> Option<bool> {
        match (self.peek(1), self.peek(2)) {
            (Some(b'('), Some(b'(')) => {
                let end = self.balanced(self.i + 1, b'(', b')')?;
                buf.extend_from_slice(self.s.get(self.i..end).unwrap_or_default());
                self.i = end;
                Some(false)
            }
            (Some(b'('), _) => {
                self.i += 2;
                let inner = self.sub()?;
                buf.extend_from_slice(b"$(");
                buf.extend_from_slice(inner.as_bytes());
                buf.push(b')');
                Some(false)
            }
            (Some(b'{'), _) => {
                let end = self.balanced(self.i + 1, b'{', b'}')?;
                buf.extend_from_slice(self.s.get(self.i..end).unwrap_or_default());
                self.i = end;
                Some(false)
            }
            (Some(b'\''), _) => {
                self.i += 2;
                loop {
                    match self.peek(0)? {
                        b'\'' => break,
                        b'\\' => {
                            buf.push(self.peek(1)?);
                            self.i += 2;
                        }
                        c => {
                            buf.push(c);
                            self.i += 1;
                        }
                    }
                }
                self.i += 1;
                Some(true)
            }
            (Some(b'"'), _) => {
                self.i += 2;
                self.dquote(buf)?;
                Some(true)
            }
            _ => {
                buf.push(b'$');
                self.i += 1;
                Some(false)
            }
        }
    }

    fn balanced(&self, from: usize, open: u8, close: u8) -> Option<usize> {
        let mut depth = 0usize;
        let rest = self.s.get(from..)?;
        for (k, &c) in rest.iter().enumerate() {
            if c == open {
                depth += 1;
            } else if c == close {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(from + k + 1);
                }
            }
        }
        None
    }

    fn backtick(&mut self, buf: &mut Vec<u8>) -> Option<()> {
        self.i += 1;
        let mut inner = Vec::new();
        loop {
            match self.peek(0)? {
                b'`' => break,
                b'\\' if matches!(self.peek(1), Some(b'`' | b'\\' | b'$')) => {
                    inner.push(self.peek(1)?);
                    self.i += 2;
                }
                c => {
                    inner.push(c);
                    self.i += 1;
                }
            }
        }
        self.i += 1;
        buf.push(b'`');
        buf.extend_from_slice(&inner);
        buf.push(b'`');
        self.nested.push(text(&inner));
        Some(())
    }

    fn sub(&mut self) -> Option<String> {
        if self.depth >= MAX_NESTING {
            return None;
        }
        self.depth += 1;
        let start = self.i;
        let (nested, bodies) = (self.nested.len(), self.bodies.len());
        self.list(true)?;
        self.depth -= 1;
        self.nested.truncate(nested);
        self.bodies.truncate(bodies);
        let inner = text(
            self.s
                .get(start..self.i.saturating_sub(1))
                .unwrap_or_default(),
        );
        self.nested.push(inner.clone());
        Some(inner)
    }
}
