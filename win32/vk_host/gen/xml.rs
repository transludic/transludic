//! A reader for the XML that vk.xml uses: elements, attributes, text, comments, the five standard
//! entities. No DTD, CDATA or processing instructions beyond the first line. An unexpected input
//! stops the build with its line number.

#[derive(Debug, Default)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

#[derive(Debug)]
pub enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|c| match c {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    pub fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.elements().filter(move |e| e.name == name)
    }

    /// The text of the first child element of that name.
    pub fn child_text(&self, name: &str) -> Option<String> {
        self.named(name).next().map(Element::text)
    }

    /// All text inside, `<comment>` elements left out.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for c in &self.children {
            match c {
                Node::Text(t) => s.push_str(t),
                Node::Element(e) if e.name != "comment" => s.push_str(&e.text()),
                Node::Element(_) => {}
            }
        }
        s
    }
}

struct Reader<'a> {
    src: &'a str,
    at: usize,
}

/// The document's root element.
pub fn parse(src: &str) -> Element {
    let mut r = Reader { src, at: 0 };
    loop {
        r.skip_until("<");
        if r.eat("<?") {
            r.skip_until("?>");
            r.expect("?>");
        } else if r.eat("<!--") {
            r.skip_until("-->");
            r.expect("-->");
        } else {
            return r.element();
        }
    }
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.at..]
    }

    fn fail(&self, what: &str) -> ! {
        let line = self.src[..self.at].matches('\n').count() + 1;
        panic!("vk.xml line {line}: {what}");
    }

    fn eat(&mut self, s: &str) -> bool {
        let yes = self.rest().starts_with(s);
        if yes {
            self.at += s.len();
        }
        yes
    }

    fn expect(&mut self, s: &str) {
        if !self.eat(s) {
            self.fail(&format!("{s:?} expected"));
        }
    }

    /// Moves to the next `s` and returns what was passed over.
    fn skip_until(&mut self, s: &str) -> &'a str {
        let rest = self.rest();
        let Some(n) = rest.find(s) else {
            self.fail(&format!("{s:?} not found"))
        };
        self.at += n;
        &rest[..n]
    }

    fn name(&mut self) -> String {
        let rest = self.rest();
        let end = rest
            .find(|c: char| c.is_whitespace() || "=/>".contains(c))
            .unwrap_or(rest.len());
        if end == 0 {
            self.fail("a name expected");
        }
        self.at += end;
        rest[..end].to_string()
    }

    fn space(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start().len();
    }

    fn element(&mut self) -> Element {
        self.expect("<");
        let mut e = Element {
            name: self.name(),
            ..Default::default()
        };
        loop {
            self.space();
            if self.eat("/>") {
                return e;
            }
            if self.eat(">") {
                break;
            }
            let key = self.name();
            self.space();
            self.expect("=");
            self.space();
            let quote = if self.eat("\"") {
                "\""
            } else {
                self.expect("'");
                "'"
            };
            let value = self.skip_until(quote);
            let value = self.unescape(value);
            self.expect(quote);
            e.attrs.push((key, value));
        }
        loop {
            let text = self.skip_until("<");
            if !text.is_empty() {
                let text = self.unescape(text);
                e.children.push(Node::Text(text));
            }
            if self.eat("<!--") {
                self.skip_until("-->");
                self.expect("-->");
            } else if self.eat("</") {
                let end = self.name();
                if end != e.name {
                    self.fail(&format!("</{end}> closes <{}>", e.name));
                }
                self.space();
                self.expect(">");
                return e;
            } else {
                let child = self.element();
                e.children.push(Node::Element(child));
            }
        }
    }

    fn unescape(&self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(i) = rest.find('&') {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            let entities = [
                ("&lt;", '<'),
                ("&gt;", '>'),
                ("&amp;", '&'),
                ("&quot;", '"'),
                ("&apos;", '\''),
            ];
            let Some((name, c)) = entities.iter().find(|(n, _)| rest.starts_with(n)) else {
                self.fail("unknown entity")
            };
            out.push(*c);
            rest = &rest[name.len()..];
        }
        out.push_str(rest);
        out
    }
}
