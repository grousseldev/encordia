// Text an agent wrote (a Prompt, a Reply, a deliverable) rendered as
// GitHub-flavoured Markdown (tables, task lists, strikethrough, autolinks),
// as agents write it. Raw HTML in the text is shown as text, never parsed.

import Markdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import { useTheme } from '../lib/useTheme'

const REMARK_PLUGINS = [remarkGfm]

export function MarkdownText({ text, className = '' }: { text: string; className?: string }) {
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
        components={{ a: (props) => <a {...props} target="_blank" rel="noreferrer" /> }}
      >
        {text}
      </Markdown>
    </div>
  )
}
