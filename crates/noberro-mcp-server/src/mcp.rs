//! The agent tools as an MCP server: a thin adapter from rmcp's server handler to [`Agents`].

use std::sync::Arc;

use noberro_agents::{Agents, ToolDef};
use rmcp::model::{
  CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, JsonObject, ListToolsResult,
  PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::{MaybeSendFuture, RequestContext, RoleServer};
use rmcp::{ErrorData, ServerHandler};
use serde_json::Value;

/// The implementation name this server reports to MCP clients (`setup` registers it under `herdr`).
pub const IMPLEMENTATION_NAME: &str = "noberro";

/// The MCP server over a set of agent tools. Cloning shares them.
#[derive(Clone)]
pub struct McpServer {
  agents: Arc<Agents>,
}

impl McpServer {
  /// The server over `agents`.
  pub fn new(agents: Agents) -> Self {
    Self {
      agents: Arc::new(agents),
    }
  }

  /// A provider connecting on this session's behalf must not be able to ask the session itself.
  pub(crate) fn direct_only(&self) -> Self {
    Self::new((*self.agents).clone().without_conversation())
  }

  fn tools(&self) -> Vec<Tool> {
    self.agents.tool_defs().into_iter().map(mcp_tool).collect()
  }
}

/// A [`ToolDef`] as an MCP tool. The destructive hint only means something for a tool that is not read-only, so it
/// is left out for those.
fn mcp_tool(tool: ToolDef) -> Tool {
  let mut annotations = ToolAnnotations::new()
    .read_only(tool.read_only)
    .idempotent(tool.idempotent)
    .open_world(tool.open_world);
  if !tool.read_only {
    annotations = annotations.destructive(tool.destructive);
  }
  let mut mcp =
    Tool::new(tool.name, tool.description, Arc::new(object(tool.input_schema))).with_annotations(annotations);
  if let Some(output) = tool.output_schema {
    mcp = mcp.with_raw_output_schema(Arc::new(object(output)));
  }
  mcp
}

fn object(schema: Value) -> JsonObject {
  match schema {
    Value::Object(object) => object,
    _ => JsonObject::new(),
  }
}

impl ServerHandler for McpServer {
  fn get_info(&self) -> ServerConfig {
    let server = ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
      .with_server_info(Implementation::new(IMPLEMENTATION_NAME, env!("CARGO_PKG_VERSION")));
    let intro = self.agents.intro();
    if intro.is_empty() {
      server
    } else {
      server.with_instructions(intro)
    }
  }

  fn list_tools(
    &self,
    _request: Option<PaginatedRequestParams>,
    _context: RequestContext<RoleServer>,
  ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + MaybeSendFuture + '_ {
    std::future::ready(Ok(ListToolsResult::with_all_items(self.tools())))
  }

  fn get_tool(&self, name: &str) -> Option<Tool> {
    self.tools().into_iter().find(|tool| tool.name == name)
  }

  async fn call_tool(
    &self,
    request: CallToolRequestParams,
    _context: RequestContext<RoleServer>,
  ) -> Result<CallToolResponse, ErrorData> {
    if !self.agents.tool_defs().iter().any(|tool| tool.name == request.name) {
      return Err(ErrorData::invalid_params(
        format!("no tool named {}", request.name),
        None,
      ));
    }
    let arguments = request.arguments.map_or(Value::Null, Value::Object);
    let outcome = self.agents.call(&request.name, arguments).await;
    let content = vec![ContentBlock::text(outcome.text)];
    let mut result = if outcome.is_error {
      CallToolResult::error(content)
    } else {
      CallToolResult::success(content)
    };
    result.structured_content = outcome.structured;
    Ok(result.into())
  }
}
