pub(super) fn tool(name: &str) -> Option<&'static str> {
    Some(match name {
        "get_access" | "update_access" => "access:manage",
        "list_session_links" => "artifacts:read",
        "link_session" | "unlink_session" | "show_page" | "answer_message" => "artifacts:write",
        "list_launchable_artifacts"
        | "list_importable_artifacts"
        | "notification_status"
        | "notification_impact" => "artifacts:read",
        "list_shells"
        | "list_artifacts"
        | "get_artifact"
        | "list_artifact_versions"
        | "get_artifact_version"
        | "list_builds"
        | "get_build"
        | "get_build_logs"
        | "list_origins" => "artifacts:read",
        "create_artifact" | "update_artifact" | "delete_artifact" | "promote_artifact"
        | "request_build" | "cancel_build" | "create_origin" | "update_origin"
        | "delete_origin" => "artifacts:write",
        "list_connections" | "get_connection" => "connections:read",
        "create_connection" | "update_connection" | "delete_connection" | "test_connection" => {
            "connections:write"
        }
        "list_stores"
        | "get_store"
        | "get_record"
        | "find_records"
        | "list_related_records"
        | "list_objects"
        | "read_object" => "stores:read",
        "create_store" | "update_store" | "delete_store" | "write_batch" | "put_object"
        | "move_object" | "delete_object" => "stores:write",
        _ => return None,
    })
}

pub(super) fn resource(uri: &str) -> Option<&'static str> {
    match uri.strip_prefix("artifacts://")?.split('/').next()? {
        "shells" | "artifacts" | "builds" | "origins" => Some("artifacts:read"),
        "connections" => Some("connections:read"),
        "stores" => Some("stores:read"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_tool_permissions() {
        assert_eq!(tool("get_build_logs"), Some("artifacts:read"));
        assert_eq!(tool("request_build"), Some("artifacts:write"));
        assert_eq!(tool("test_connection"), Some("connections:write"));
        assert_eq!(tool("list_connections"), Some("connections:read"));
        assert_eq!(tool("read_object"), Some("stores:read"));
        assert_eq!(tool("move_object"), Some("stores:write"));
        assert_eq!(tool("write_batch"), Some("stores:write"));
        assert_eq!(tool("list_unknown"), None);
    }

    #[test]
    fn resource_roots_are_exact() {
        for path in ["stores", "stores/{id}", "stores/a/objects/b?revision=7"] {
            assert_eq!(
                resource(&format!("artifacts://{path}")),
                Some("stores:read")
            );
        }
        assert_eq!(
            resource("artifacts://connections/a"),
            Some("connections:read")
        );
        assert_eq!(
            resource("artifacts://builds/a/logs"),
            Some("artifacts:read")
        );
        for path in ["", "storesx", "%73tores", "stores%2Fid", "artifacts@stores"] {
            assert_eq!(resource(&format!("artifacts://{path}")), None);
        }
    }
}
