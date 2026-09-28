// Runs ELK on the pure graph model (`graph.ts`) and returns React Flow
// nodes and edges with computed positions (spec #46). Not unit-tested: ELK
// positions are the front's one seam left to manual/browser verification
// (see the spec's Testing Decisions).

import ELK, { type ElkNode } from 'elkjs/lib/elk.bundled.js'
import type { Edge, Node } from '@xyflow/react'
import type { GraphModel } from './graph'

const elk = new ELK()

// All nodes share one size, so ELK can lay them out without measuring the
// DOM first.
export const NODE_WIDTH = 220
export const NODE_HEIGHT = 88

export interface AgentNodeData extends Record<string, unknown> {
  label: string
  model: string
  cost: string
  duration: string
  tokens: string
}

export type AgentFlowNode = Node<AgentNodeData, 'agent'>

export interface LaidOutGraph {
  nodes: AgentFlowNode[]
  edges: Edge[]
}

/** Layered, top-down (spec #46): ELK is told to keep the model's node
 * order within a layer, so sibling order (most recently started first,
 * from `sessionToGraph`) is also the left-to-right order on screen. */
export async function layoutGraph(graph: GraphModel): Promise<LaidOutGraph> {
  if (graph.nodes.length === 0) {
    return { nodes: [], edges: [] }
  }

  const elkGraph: ElkNode = {
    id: 'root',
    layoutOptions: {
      'elk.algorithm': 'layered',
      'elk.direction': 'DOWN',
      'elk.layered.considerModelOrder.strategy': 'NODES_AND_EDGES',
      'elk.layered.crossingMinimization.forceNodeModelOrder': 'true',
      'elk.spacing.nodeNode': '32',
      'elk.layered.spacing.nodeNodeBetweenLayers': '64',
    },
    children: graph.nodes.map((node) => ({ id: node.id, width: NODE_WIDTH, height: NODE_HEIGHT })),
    edges: graph.edges.map((edge) => ({
      id: `${edge.source}->${edge.target}`,
      sources: [edge.source],
      targets: [edge.target],
    })),
  }

  const result = await elk.layout(elkGraph)
  const positionById = new Map((result.children ?? []).map((child) => [child.id, child]))

  return {
    nodes: graph.nodes.map((node) => {
      const positioned = positionById.get(node.id)
      return {
        id: node.id,
        type: 'agent',
        position: { x: positioned?.x ?? 0, y: positioned?.y ?? 0 },
        style: { width: NODE_WIDTH, height: NODE_HEIGHT },
        data: {
          label: node.label,
          model: node.model,
          cost: node.cost,
          duration: node.duration,
          tokens: node.tokens,
        },
      }
    }),
    edges: graph.edges.map((edge) => ({
      id: `${edge.source}->${edge.target}`,
      source: edge.source,
      target: edge.target,
    })),
  }
}
