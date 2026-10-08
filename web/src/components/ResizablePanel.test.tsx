import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { ResizablePanel } from './ResizablePanel'

function render() {
  return renderToStaticMarkup(
    <ResizablePanel kind="workflow" defaultClassName="w-[40%] min-w-96" minWidth={384}>
      <p>content</p>
    </ResizablePanel>,
  )
}

describe('ResizablePanel', () => {
  it('draws a focusable vertical separator for its handle', () => {
    const html = render()
    expect(html).toContain('role="separator"')
    expect(html).toContain('aria-orientation="vertical"')
    expect(html).toContain('tabindex="0"')
  })

  it('gives the handle a width in aria-valuenow, within its bounds', () => {
    const html = render()
    expect(html).toMatch(/aria-valuenow="\d+"/)
    expect(html).toContain('aria-valuemin="384"')
  })

  it('keeps the default CSS width until the user drags', () => {
    const html = render()
    expect(html).toContain('w-[40%] min-w-96')
    expect(html).not.toContain('style=')
  })

  it('renders its children inside an aside', () => {
    expect(render()).toMatch(/<aside[^>]*><p>content<\/p><\/aside>/)
  })
})
