import { describe, expect, it } from 'vitest';
import { cleanInto, cleaned, fieldHtml } from '../editorHtml';

describe('field HTML', () => {
  it('keeps formatting and drops scripts, handlers and foreign URLs', () => {
    const el = document.createElement('div');
    cleanInto(el, '<b onclick="x()">bold</b><script>alert(1)</script><iframe src="x"></iframe><span style="background:url(x)">s</span>', 'nexti://localhost');
    expect(el.innerHTML).toBe('<b>bold</b>alert(1)<span>s</span>');
  });

  it('serves media from the collection and stores bare names', () => {
    const el = document.createElement('div');
    cleanInto(el, '<img src="cat.png"><img src="https://example.com/x.png">', 'nexti://localhost');
    expect(el.querySelector('img')!.getAttribute('src')).toBe('nexti://localhost/media/cat.png');
    expect(fieldHtml(el)).toBe('<img src="cat.png"><img>');
    expect(cleaned('<img src="a b.png">', 'nexti://localhost').imageSrc).toBe('nexti://localhost/media/a%20b.png');
  });

  it('treats a lone line break as empty', () => {
    const el = document.createElement('div');
    el.innerHTML = '<br>';
    expect(fieldHtml(el)).toBe('');
  });
});
