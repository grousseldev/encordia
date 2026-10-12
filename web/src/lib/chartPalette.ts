// What the Recharts charts share: the bars' colors, in series order, and the
// text of a USD amount on an axis or in a tooltip.

export const PALETTE = [
  '#2563eb',
  '#d97706',
  '#16a34a',
  '#9333ea',
  '#dc2626',
  '#0891b2',
  '#ca8a04',
  '#db2777',
  '#4b5563',
]

export function usd(value: number): string {
  return `$${value.toFixed(4)}`
}
