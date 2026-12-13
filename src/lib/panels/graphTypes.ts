export type GraphNodeKind = "center" | "note" | "tag" | "attachment" | "ghost";

export interface GraphNode {
  id: string;
  label: string;
  kind: GraphNodeKind;
  target?: string;
  color?: string;
}

export interface GraphLink {
  source: string;
  target: string;
  value?: number;
}
