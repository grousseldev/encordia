// Lays out a step graph (a template's or a Workflow's) with ELK, off the
// render: `null` until the layout of the current `graphKey` is ready, so a
// different graph opening never shows the previous one's positions. The
// layout of an earlier `graph` of the same key stays on screen until its
// successor is ready (a Workflow refetched on a status change).

import { useEffect, useState } from 'react'
import type { GraphModel, StepGraphNode } from './graph'
import { layoutStepGraph, type LaidOutGraph, type StepFlowNode } from './layout'

export function useStepLayout(
  graphKey: string,
  graph: GraphModel<StepGraphNode>,
): LaidOutGraph<StepFlowNode> | null {
  const [laidOut, setLaidOut] = useState<{ key: string; graph: LaidOutGraph<StepFlowNode> } | null>(
    null,
  )

  useEffect(() => {
    let cancelled = false
    layoutStepGraph(graph).then((result) => {
      if (!cancelled) setLaidOut({ key: graphKey, graph: result })
    })
    return () => {
      cancelled = true
    }
  }, [graph, graphKey])

  return laidOut?.key === graphKey ? laidOut.graph : null
}
