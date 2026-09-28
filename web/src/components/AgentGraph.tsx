// Renders the laid-out Agent graph (spec #46): nodes are not draggable and
// not connectable, pan/zoom are on with zoom controls and a fit-view
// button. `fitView` (the boolean prop below) only runs once, when React
// Flow mounts, which is exactly "fits the whole graph when a session is
// first opened, never again on its own": `graphKey` remounts the whole
// component (and so re-fits) only when a different session opens.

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
import type { AgentFlowNode } from '../lib/layout'

function AgentNodeView({ data, selected }: NodeProps<AgentFlowNode>) {
  return (
    <div
      className={`flex h-full flex-col justify-between rounded-md border bg-white px-3 py-2 text-xs shadow-sm ${
        selected ? 'border-blue-500 ring-2 ring-blue-300' : 'border-neutral-300'
      }`}
    >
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
        <span>{data.cost}</span>
        <span>{data.duration}</span>
        <span>{data.tokens}</span>
      </div>
      <Handle type="source" position={Position.Bottom} style={{ visibility: 'hidden' }} />
    </div>
  )
}

const nodeTypes = { agent: AgentNodeView }

export interface AgentGraphProps {
  graphKey: string
  nodes: AgentFlowNode[]
  edges: Edge[]
  selectedAgentId: string | null
  onSelectAgent: (agentId: string | null) => void
}

export function AgentGraph({ graphKey, nodes, edges, selectedAgentId, onSelectAgent }: AgentGraphProps) {
  const flowNodes = nodes.map((node) => ({ ...node, selected: node.id === selectedAgentId }))

  const handleNodeClick: NodeMouseHandler<AgentFlowNode> = (_event, node) => {
    onSelectAgent(node.id)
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
      onPaneClick={() => onSelectAgent(null)}
    >
      <Background />
      <Controls />
    </ReactFlow>
  )
}
