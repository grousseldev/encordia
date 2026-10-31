import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { MarkdownPreviewView, type PreviewState } from './MarkdownPreviewDialog'

function render(state: PreviewState, path = 'docs/plan.md') {
  return renderToStaticMarkup(<MarkdownPreviewView path={path} state={state} onClose={() => {}} />)
}

describe('MarkdownPreviewView', () => {
  it('is a large modal dialog titled by the path', () => {
    const markup = render({ status: 'loading' })

    expect(markup).toContain('role="dialog"')
    expect(markup).toContain('max-w-4xl')
    const labelledBy = markup.match(/aria-labelledby="([^"]+)"/)?.[1]
    expect(markup).toMatch(new RegExp(`<h2[^>]*id="${labelledBy}"[^>]*>docs/plan.md</h2>`))
  })

  it('says it is loading while the request runs', () => {
    expect(render({ status: 'loading' })).toContain('Loading the file…')
  })

  it('renders the text as Markdown: a # title is an h1', () => {
    const markup = render({ status: 'ready', content: { text: '# Plan\n\nSome *text*.\n' } })

    expect(markup).toMatch(/<h1[^>]*>Plan<\/h1>/)
    expect(markup).toContain('<em>text</em>')
    expect(markup).not.toContain('Loading the file')
  })

  it('shows the reason, never an error, for a file with no content', () => {
    const markup = render({ status: 'ready', content: { reason: 'the file is not UTF-8' } })

    expect(markup).toContain('the file is not UTF-8')
    expect(markup).not.toContain('role="alert"')
  })

  it('keeps the title and the Close button outside the scrolling rendering', () => {
    const markup = render({ status: 'ready', content: { text: '# Plan\n' } })

    const scroll = markup.match(/<div class="[^"]*overflow-y-auto[^"]*"[^>]*>(.*?)<\/div><div class="[^"]*border-t/s)
    expect(scroll, markup).not.toBeNull()
    expect(scroll?.[0]).toContain('max-h-[70vh]')
    expect(scroll?.[1]).toContain('<h1')
    expect(scroll?.[1]).not.toContain('Close')
    expect(markup.indexOf('<h2')).toBeLessThan(markup.indexOf('overflow-y-auto'))
    expect(markup.indexOf('>Close</button>')).toBeGreaterThan(markup.indexOf('overflow-y-auto'))
  })

  it('has a Close button', () => {
    expect(render({ status: 'loading' })).toMatch(/<button[^>]*>Close<\/button>/)
  })
})
