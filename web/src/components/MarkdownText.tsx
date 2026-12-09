// Text an agent wrote (a Prompt, a Reply, a deliverable) rendered as
// GitHub-flavoured Markdown (tables, task lists, strikethrough, autolinks),
// as agents write it. Raw HTML in the text is shown as text, never parsed.

import Markdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { useTheme } from '../lib/useTheme'

const REMARK_PLUGINS = [remarkGfm]

/** A relative path: no URL scheme, not an anchor, not a network-path reference. */
function isRelativePath(href: string): boolean {
  return !/^([a-z][a-z0-9+.-]*:|#|\/\/)/i.test(href)
}

export interface MarkdownTextProps {
  text: string
  className?: string
  /** Called with the `href` of a clicked relative link instead of opening it
   * (the page it would open is not the file the text names). Without it,
   * every link opens in a new tab. */
  onLocalLink?: (href: string) => void
}

export function MarkdownText({ text, className = '', onLocalLink }: MarkdownTextProps) {
  const { theme } = useTheme()
  return (
    // Typography wraps inline code in literal backticks: a grey chip
    // instead (not inside a code block, which keeps its dark style).
    <div
      className={`prose prose-sm ${theme === 'dark' ? 'prose-invert ' : ''}max-w-none break-words prose-code:font-normal prose-code:before:content-none prose-code:after:content-none [&_:not(pre)>code]:rounded [&_:not(pre)>code]:bg-surface-2 [&_:not(pre)>code]:px-1 ${className}`}
    >
      <Markdown
        remarkPlugins={REMARK_PLUGINS}
        // A link opens next to encordia rather than replacing it.
        components={{
          a: (props) => {
            const href = props.href
            if (onLocalLink !== undefined && href !== undefined && isRelativePath(href)) {
              return (
                <a
                  {...props}
                  onClick={(event) => {
                    event.preventDefault()
                    onLocalLink(href)
                  }}
                />
              )
            }
            return <a {...props} target="_blank" rel="noreferrer" />
          },
        }}
      >
        {text}
      </Markdown>
    </div>
  )
}
