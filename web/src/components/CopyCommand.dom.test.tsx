// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'
import { CopyCommand } from './CopyCommand'

afterEach(cleanup)

describe('CopyCommand, the Open in VS Code link', () => {
  it('shows no link without the path prop', () => {
    render(<CopyCommand command="cd /tmp" label="Copy cd command" />)
    fireEvent.click(screen.getByRole('button', { name: 'Copy cd command' }))

    expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy()
    expect(screen.queryByRole('link')).toBeNull()
  })
})
