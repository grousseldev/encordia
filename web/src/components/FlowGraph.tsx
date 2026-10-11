// Renders a laid-out graph, of agents (spec #46) or of a template's steps
// (milestone 5, spec #87): nodes are not draggable and not connectable,
// pan/zoom are on with zoom controls and a fit-view button. `fitView` (the
// boolean prop below) only runs once, when React Flow mounts, which is
// exactly "fits the whole graph when a session is first opened, never
// again on its own": `graphKey` remounts the whole component (and so
// re-fits) only when a different session or template opens.

import {
  Background,
  Controls,
  Handle,
  Position,
  ReactFlow,
  type Edge,
  type NodeMouseHandler,
  type NodeProps,
} from '@xyflow/react'
import '@xyflow/react/dist/style.css'
import type { AgentFlowNode, StepFlowNode } from '../lib/layout'
import { StatusBadge } from './StatusBadge'
import { StepNodeBadges } from './StepNodeBadges'

function nodeClassName(selected: boolean | undefined): string {
  return `flex h-full flex-col justify-between rounded-md border bg-white px-3 py-2 text-xs shadow-sm ${
    selected ? 'border-blue-500 ring-2 ring-blue-300' : 'border-neutral-300'
  }`
}

function AgentNodeView({ data, selected }: NodeProps<AgentFlowNode>) {
  return (
    <div className={nodeClassName(selected)}>
      {/* Not connectable (`nodesConnectable={false}` below): these only
          give React Flow an anchor to route edges to/from this node. */}
      <Handle type="target" position={Position.Top} style={{ visibility: 'hidden' }} />
      <div className="truncate font-medium" title={data.label}>
        {data.label}
      </div>
      <div className="truncate text-neutral-500" title={data.model}>
        {data.model}
      </div>
      <div className="flex justify-between gap-2 text-neutral-500">
        <span title={data.costTitle}>{data.cost}</span>
        <span>{data.duration}</span>
        <span>{data.tokens}</span>
      </div>
      <Handle type="source" position={Position.Bottom} style={{ visibility: 'hidden' }} />
    </div>
  )
}

function StepNodeView({ data, id, selected }: NodeProps<StepFlowNode>) {
  const skills = data.skills.join(', ')
  return (
    <div className={nodeClassName(selected)}>
      <Handle type="target" position={Position.Left} style={{ visibility: 'hidden' }} />
      <div className="flex items-baseline justify-between gap-2">
        <div className="truncate font-medium" title={data.label ?? id}>
          {data.label ?? id}
        </div>
        {data.status !== undefined && <StatusBadge status={data.status} />}
      </div>
      <div className="truncate text-neutral-500">
        {data.source} · {data.effort}
      </div>
      <div className="truncate text-neutral-500" title={data.model}>
        {data.model}
      </div>
      <div className="truncate text-neutral-500" title={skills}>
        {skills === '' ? 'no skill' : skills}
      </div>
      <StepNodeBadges data={data} />
      <Handle type="source" position={Position.Right} style={{ visibility: 'hidden' }} />
    </div>
  )
}

const nodeTypes = { agent: AgentNodeView, step: StepNodeView }

type FlowNode = AgentFlowNode | StepFlowNode

export interface FlowGraphProps {
  graphKey: string
  nodes: FlowNode[]
  edges: Edge[]
  selectedId: string | null
  onSelect: (id: string | null) => void
}

export function FlowGraph({ graphKey, nodes, edges, selectedId, onSelect }: FlowGraphProps) {
  const flowNodes = nodes.map((node) => ({ ...node, selected: node.id === selectedId }))

  const handleNodeClick: NodeMouseHandler<FlowNode> = (_event, node) => {
    onSelect(node.id)
  }

  return (
    <ReactFlow
      key={graphKey}
      nodes={flowNodes}
      edges={edges}
      nodeTypes={nodeTypes}
      nodesDraggable={false}
      nodesConnectable={false}
      // React Flow's default `minZoom` (0.5) can be tighter than what a
      // wide session (many top-level agents) needs to fully fit on open;
      // a much lower floor lets `fitView` always show the whole graph.
      minZoom={0.05}
      fitView
      onNodeClick={handleNodeClick}
      onPaneClick={() => onSelect(null)}
    >
      <Background />
      <Controls />
    </ReactFlow>
  )
}
