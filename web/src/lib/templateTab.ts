// The tabs of a template page and the `?tab=` value that names one
// (milestone 7c, spec #214): "Steps" is today's page and the default,
// "Workflows" charts the template's Workflows. The page reads the URL with
// `templateTab`, draws its tab bar from `TEMPLATE_TABS`.

export type TemplateTab = 'steps' | 'workflows'

/** Each tab and its label, in tab bar order. */
export const TEMPLATE_TABS: [TemplateTab, string][] = [
  ['steps', 'Steps'],
  ['workflows', 'Workflows'],
]

/** The tab a `?tab=` value names. Any other value (none included) is
 * Steps. */
export function templateTab(param: string | null): TemplateTab {
  return param === 'workflows' ? 'workflows' : 'steps'
}
