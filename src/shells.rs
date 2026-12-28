use crate::rpc::{
    ListShellsRequest, ListShellsResponse, Shell, artifact_service_server::ArtifactService,
};
use tonic::{Request, Response, Status};

pub struct Catalog(pub sqlx::PgPool);

struct Release {
    id: &'static str,
    name: &'static str,
    bridge_version: &'static str,
    extensions: &'static [&'static str],
    entry: &'static str,
    source: &'static str,
}

const RELEASES: &[Release] = &[
    Release {
        id: "solid-v0",
        name: "Solid v0",
        bridge_version: "v0",
        extensions: &[".tsx", ".jsx", ".ts", ".js"],
        entry: "src/App.tsx",
        source: include_str!("../shells/solid-v0/App.tsx"),
    },
    Release {
        id: "svelte-v0",
        name: "Svelte v0",
        bridge_version: "v0",
        extensions: &[".svelte", ".ts", ".js"],
        entry: "src/App.svelte",
        source: include_str!("../shells/svelte-v0/App.svelte"),
    },
    Release {
        id: "mcp-v1",
        name: "MCP server (headless)",
        bridge_version: "v1",
        extensions: &["artifact.json"],
        entry: "artifact.json",
        source: "{\"abi\":1,\"external\":false,\"tools\":[]}\n",
    },
];

pub fn validate_entry(id: &str, entry: &str) -> Result<(), Status> {
    let shell = RELEASES
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| Status::invalid_argument("Select a bundled shell in Settings."))?;
    if (id == "mcp-v1" && entry != shell.entry)
        || !shell.extensions.iter().any(|ext| entry.ends_with(ext))
    {
        return Err(Status::invalid_argument(format!(
            "{} requires an entry ending in {}.",
            shell.name,
            shell.extensions.join(" or ")
        )));
    }
    Ok(())
}

#[tonic::async_trait]
impl ArtifactService for Catalog {
    async fn revoke_browsers(
        &self,
        req: Request<crate::rpc::RevokeBrowsersRequest>,
    ) -> Result<Response<crate::rpc::RevokeBrowsersResponse>, Status> {
        let id = uuid::Uuid::parse_str(&req.into_inner().id)
            .map_err(|_| Status::invalid_argument("Invalid UUID"))?;
        crate::access::allowed(&self.0, "artifact", id, "admin").await?;
        sqlx::query("DELETE FROM installations i USING documents d
            WHERE i.owner_id=$1 AND i.artifact_id=$2 AND d.owner_id=i.owner_id
            AND d.kind='artifact' AND d.id=i.artifact_id AND can_access(d.principal,d.acl,$3,'admin')")
            .bind(crate::OWNER)
            .bind(id)
            .bind(crate::access::actor())
            .execute(&self.0)
            .await
            .map_err(crate::internal)?;
        Ok(Response::new(crate::rpc::RevokeBrowsersResponse {}))
    }
    async fn launch_artifact(
        &self,
        req: Request<crate::rpc::LaunchArtifactRequest>,
    ) -> Result<Response<crate::rpc::LaunchArtifactResponse>, Status> {
        crate::launch::open(&self.0, req.into_inner())
            .await
            .map(Response::new)
    }
    async fn close_launch(
        &self,
        req: Request<crate::rpc::CloseLaunchRequest>,
    ) -> Result<Response<crate::rpc::CloseLaunchResponse>, Status> {
        crate::launch::close(&self.0, req.into_inner().launch_id).await?;
        Ok(Response::new(crate::rpc::CloseLaunchResponse {}))
    }
    async fn promote_artifact_version(
        &self,
        req: Request<crate::rpc::PromoteArtifactVersionRequest>,
    ) -> Result<Response<crate::rpc::PromoteArtifactVersionResponse>, Status> {
        let req = req.into_inner();
        let build = crate::builds::promote(
            &self.0,
            &req.id,
            req.version_id
                .parse()
                .map_err(|_| Status::invalid_argument("Invalid version"))?,
            req.expected_revision
                .parse()
                .map_err(|_| Status::invalid_argument("Invalid revision"))?,
        )
        .await?;
        Ok(Response::new(crate::rpc::PromoteArtifactVersionResponse {
            build: Some(build),
            ..Default::default()
        }))
    }
    async fn list_shells(
        &self,
        _: Request<ListShellsRequest>,
    ) -> Result<Response<ListShellsResponse>, Status> {
        let shells = RELEASES
            .iter()
            .filter(|s| s.id != "mcp-v1" || crate::endpoints::enabled())
            .map(|s| Shell {
                id: s.id.into(),
                display_name: s.name.into(),
                bridge_version: s.bridge_version.into(),
                entry_extensions: s.extensions.iter().map(|ext| ext.to_string()).collect(),
                default_entry: s.entry.into(),
                starter_source: s.source.into(),
            })
            .collect();
        Ok(Response::new(ListShellsResponse { shells }))
    }
}
