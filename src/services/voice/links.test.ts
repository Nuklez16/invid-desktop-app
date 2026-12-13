import assert from 'node:assert/strict';
import { test } from 'node:test';
import { LINK_MAX, type LinkSegment, parseLinks, safeUrl } from './links.ts';

type Link = Extract<LinkSegment, { kind: 'link' }>;
const links = (text: string) => parseLinks(text).segments.filter((part): part is Link => part.kind === 'link');
const joined = (text: string) => parseLinks(text).segments.map((part) => part.text).join('');

test('plain text is one text segment', () => {
  assert.deepEqual(parseLinks('Read the rules first.'), { segments: [{ kind: 'text', text: 'Read the rules first.' }], images: [] });
  assert.deepEqual(parseLinks(''), { segments: [], images: [] });
});

test('http and https addresses become links between text', () => {
  assert.deepEqual(parseLinks('Rules: https://invid.au/rules and http://example.com/a?b=1#c ok'), {
    segments: [
      { kind: 'text', text: 'Rules: ' },
      { kind: 'link', text: 'https://invid.au/rules', url: 'https://invid.au/rules' },
      { kind: 'text', text: ' and ' },
      { kind: 'link', text: 'http://example.com/a?b=1#c', url: 'http://example.com/a?b=1#c' },
      { kind: 'text', text: ' ok' },
    ],
    images: [],
  });
});

test('the segments always join back to the input', () => {
  for (const text of [
    'see (https://a.au/x).',
    'javascript:alert(1) https://ok.au',
    'x https://user:pw@a.au/ y',
    'https://a.au/1 https://a.au/2\n\nhttps://a.au/3.png',
    'https://',
  ]) assert.equal(joined(text), text);
});

test('scheme case does not matter, and the address is normalised', () => {
  assert.deepEqual(links('HTTPS://Example.COM/Path'), [{ kind: 'link', text: 'HTTPS://Example.COM/Path', url: 'https://example.com/Path' }]);
  assert.deepEqual(links('HtTp://example.com'), [{ kind: 'link', text: 'HtTp://example.com', url: 'http://example.com/' }]);
});

test('other schemes stay text, in any case', () => {
  for (const text of [
    'javascript:alert(1)',
    'JaVaScRiPt:alert(document.cookie)',
    'javascript://example.com/%0aalert(1)',
    'data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==',
    'DATA:image/png;base64,iVBORw0KGgo=',
    'file:///etc/passwd',
    'FILE://C:/Windows/win.ini',
    'vbscript:msgbox(1)',
    'ftp://example.com/a.png',
    'mailto:a@example.com',
    '//example.com/a',
    'www.example.com',
  ]) {
    assert.deepEqual(parseLinks(text), { segments: [{ kind: 'text', text }], images: [] }, text);
  }
});

test('a scheme glued to a word is not an address', () => {
  assert.deepEqual(links('xhttps://example.com'), []);
  assert.deepEqual(links('javascript:https://example.com'), [{ kind: 'link', text: 'https://example.com', url: 'https://example.com/' }]);
});

test('addresses with a user name or password stay text', () => {
  assert.deepEqual(links('https://user:secret@example.com/'), []);
  assert.deepEqual(links('https://user@example.com/'), []);
  assert.deepEqual(links('https://:pw@example.com/'), []);
});

test('addresses that do not parse, or have no host, stay text', () => {
  assert.deepEqual(links('https://'), []);
  assert.deepEqual(links('http://exa%zzmple.com'), []);
  assert.deepEqual(links('https://[::1'), []);
});

test('trailing punctuation is left out of the address', () => {
  assert.deepEqual(links('Go to https://a.au/x.'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('https://a.au/x, then'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('Really https://a.au/x?!'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('"https://a.au/x"'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links("'https://a.au/x'"), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('(see https://a.au/x)'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('(see https://a.au/x).'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('[https://a.au/x]'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('Wait https://a.au/x…'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
});

test('brackets the address opened stay in it', () => {
  assert.deepEqual(links('https://en.wikipedia.org/wiki/Opus_(audio_format)'), [
    { kind: 'link', text: 'https://en.wikipedia.org/wiki/Opus_(audio_format)', url: 'https://en.wikipedia.org/wiki/Opus_(audio_format)' },
  ]);
  assert.deepEqual(links('(https://en.wikipedia.org/wiki/Opus_(audio_format))'), [
    { kind: 'link', text: 'https://en.wikipedia.org/wiki/Opus_(audio_format)', url: 'https://en.wikipedia.org/wiki/Opus_(audio_format)' },
  ]);
});

test('characters that never belong in an address end it', () => {
  assert.deepEqual(links('<https://a.au/x>'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('https://a.au/x"onmouseover="alert(1)'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('https://a.au/x`y'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('https://a.au\\@evil.com'), [{ kind: 'link', text: 'https://a.au', url: 'https://a.au/' }]);
});

test('odd whitespace and invisible characters separate addresses', () => {
  for (const space of ['\t', '\n', '\r\n', '\u00a0', '\u2003', '\u3000', '\u2028', '\u2029', '\u200b', '\u2060', '\ufeff']) {
    assert.deepEqual(links(`https://a.au/x${space}https://b.au/y`), [
      { kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' },
      { kind: 'link', text: 'https://b.au/y', url: 'https://b.au/y' },
    ], JSON.stringify(space));
  }
});

test('control characters end an address', () => {
  assert.deepEqual(links('https://a.au/x\u0000y'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('https://a.au/x\u0085y'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
  assert.deepEqual(links('https://a.au/x\u001by'), [{ kind: 'link', text: 'https://a.au/x', url: 'https://a.au/x' }]);
});

test('international names are opened by their ASCII form and shown as written', () => {
  assert.deepEqual(links('https://bücher.de/über'), [{ kind: 'link', text: 'https://bücher.de/über', url: 'https://xn--bcher-kva.de/%C3%BCber' }]);
  assert.deepEqual(links('https://例え.jp/'), [{ kind: 'link', text: 'https://例え.jp/', url: 'https://xn--r8jz45g.jp/' }]);
  // A Cyrillic look-alike gets its own punycode name, so it can't pass for the Latin one.
  const [lookalike] = links('https://\u0430pple.com');
  assert.match(lookalike.url, /^https:\/\/xn--/);
});

test('very long addresses stay text', () => {
  const long = `https://a.au/${'x'.repeat(LINK_MAX)}`;
  assert.deepEqual(links(long), []);
  assert.equal(safeUrl(`https://a.au/${'x'.repeat(100)}`)?.hostname, 'a.au');
});

test('picture addresses are listed once, in order, by path only', () => {
  const parsed = parseLinks(
    'https://a.au/one.png https://a.au/two.JPG?size=big https://a.au/three.jpeg#x https://a.au/four.gif https://a.au/five.webp https://a.au/one.png',
  );
  assert.deepEqual(parsed.images, [
    'https://a.au/one.png',
    'https://a.au/two.JPG?size=big',
    'https://a.au/three.jpeg#x',
    'https://a.au/four.gif',
    'https://a.au/five.webp',
  ]);
  // Each picture is still a link in the text.
  assert.equal(parsed.segments.filter((part) => part.kind === 'link').length, 6);
});

test('only paths ending in a picture type are pictures', () => {
  assert.deepEqual(parseLinks('https://a.au/x.svg https://a.au/x.png.html https://a.au/?f=x.png https://a.au/#x.png https://a.au/png').images, []);
  assert.deepEqual(parseLinks('data:image/png;base64,AAAA file:///x.png javascript:x.png').images, []);
  assert.deepEqual(parseLinks('See https://a.au/pic.png.').images, ['https://a.au/pic.png']);
});

test('safeUrl allows only http and https with a host', () => {
  assert.equal(safeUrl('https://a.au/x')?.href, 'https://a.au/x');
  assert.equal(safeUrl('javascript:alert(1)'), null);
  assert.equal(safeUrl('data:text/plain,hi'), null);
  assert.equal(safeUrl('file:///etc/passwd'), null);
  assert.equal(safeUrl('https://u:p@a.au/'), null);
  assert.equal(safeUrl('not a url'), null);
});

test('hostile input parses in linear time', () => {
  const inputs = [
    `https://a.au/${')'.repeat(100_000)}`,
    `https://a.au/${'('.repeat(50_000)}${')'.repeat(50_000)}`,
    `https://a.au/x${').'.repeat(1_000)}`,
    'https://'.repeat(12_500),
    'ahttp://'.repeat(12_500),
    `${'x'.repeat(99_990)} https://a`,
  ];
  for (const text of inputs) {
    const started = performance.now();
    assert.equal(joined(text), text);
    assert.ok(performance.now() - started < 100, `${text.slice(0, 20)}… took too long`);
  }
  // Short enough after trimming, so still a link, with only what it opened kept.
  assert.deepEqual(links(`(https://a.au/x_(y)${').'.repeat(1_000)}`).map((link) => link.text), ['https://a.au/x_(y)']);
});
