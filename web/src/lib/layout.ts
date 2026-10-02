// Runs ELK on the pure graph model (`graph.ts`) and returns React Flow
// nodes and edges with computed positions (spec #46). Not unit-tested: ELK
// positions are the front's one seam left to manual/browser verification
// (see the spec's Testing Decisions).

import ELK, { type ElkNode } from 'elkjs/lib/elk.bundled.js'
import type { Edge, Node } from '@xyflow/react'
import type { GraphModel, GraphNode, StepGraphNode } from './graph'

const elk = new ELK()

// Nodes of one type share one size, so ELK can lay them out without
// measuring the DOM first.
interface NodeSize {
  width: number
  height: number
}

export const NODE_WIDTH = 220
export const NODE_HEIGHT = 88
const AGENT_SIZE: NodeSize = { width: NODE_WIDTH, height: NODE_HEIGHT }
// A step node also shows its Source, effort, skills and badges.
const STEP_SIZE: NodeSize = { width: 260, height: 124 }

// What a node shows: the graph model's node minus its id, which React Flow
// keeps on the node itself.
export type AgentNodeData = Omit<GraphNode, 'id'>
export type StepNodeData = Omit<StepGraphNode, 'id'>

export type AgentFlowNode = Node<AgentNodeData, 'agent'>
export type StepFlowNode = Node<StepNodeData, 'step'>

export interface LaidOutGraph<T extends Node = AgentFlowNode> {
  nodes: T[]
  edges: Edge[]
}

/** Layered, top-down (spec #46): ELK is told to keep the model's node
 * order within a layer, so sibling order (most recently started first,
 * from `sessionToGraph`) is also the left-to-right order on screen. */
export function layoutGraph(graph: GraphModel): Promise<LaidOutGraph<AgentFlowNode>> {
  return layoutNodes(graph, 'agent', AGENT_SIZE, 'DOWN')
}

/** The same layout for a template's or a Workflow's step graph (milestone
 * 5), but left to right: a step's dependants sit to its right, and the
 * template's step order is the top-to-bottom order within a layer. */
export function layoutStepGraph(
  graph: GraphModel<StepGraphNode>,
): Promise<LaidOutGraph<StepFlowNode>> {
  return layoutNodes(graph, 'step', STEP_SIZE, 'RIGHT')
}

async function layoutNodes<N extends { id: string }, T extends string>(
  graph: GraphModel<N>,
  type: T,
  size: NodeSize,
  direction: 'DOWN' | 'RIGHT',
): Promise<LaidOutGraph<Node<Omit<N, 'id'>, T>>> {
  if (graph.nodes.length === 0) {
    return { nodes: [], edges: [] }
  }

  const elkGraph: ElkNode = {
    id: 'root',
    layoutOptions: {
      'elk.algorithm': 'layered',
      'elk.direction': direction,
      'elk.layered.considerModelOrder.strategy': 'NODES_AND_EDGES',
      'elk.layered.crossingMinimization.forceNodeModelOrder': 'true',
      'elk.spacing.nodeNode': '32',
      'elk.layered.spacing.nodeNodeBetweenLayers': '64',
    },
    children: graph.nodes.map((node) => ({ id: node.id, ...size })),
    edges: graph.edges.map((edge) => ({
      id: `${edge.source}->${edge.target}`,
      sources: [edge.source],
      targets: [edge.target],
    })),
  }

  const result = await elk.layout(elkGraph)
  const positionById = new Map((result.children ?? []).map((child) => [child.id, child]))

  return {
    nodes: graph.nodes.map(({ id, ...data }) => {
      const positioned = positionById.get(id)
      return {
        id,
        type,
        position: { x: positioned?.x ?? 0, y: positioned?.y ?? 0 },
        style: { width: size.width, height: size.height },
        // The size is known up front: React Flow keeps a node hidden until it
        // has dimensions, and a node object replaced by a fresh layout (a
        // Workflow refetched on a status change) is measured again only when
        // its size changes, which it never does.
        initialWidth: size.width,
        initialHeight: size.height,
        data,
      }
    }),
    edges: graph.edges.map((edge) => ({
      id: `${edge.source}->${edge.target}`,
      source: edge.source,
      target: edge.target,
    })),
  }
}
