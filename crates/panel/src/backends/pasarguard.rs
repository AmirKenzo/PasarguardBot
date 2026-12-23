use async_trait::async_trait;
use pasarguard_api::PanelResult;
use pasarguard_api::client::{
    GetGroupsParams, GetNodesParams, GetUsersParams, PageParams, PanelClient, SimpleListParams, UsageParams,
};
use pasarguard_api::models::{
    AnyPayload, ConfigFormat, SystemStats, UserCreate, UserModify, UserResponse, UserSubscriptionUpdateList,
    UserUsageStatsList, UsersResponse,
};

use super::PanelBackend;

#[async_trait]
impl PanelBackend for PanelClient {
    async fn add_user(&self, user: &UserCreate) -> PanelResult<UserResponse> {
        self.create_user(user).await
    }

    async fn get_user_by_id(&self, user_id: i64) -> PanelResult<UserResponse> {
        self.get_user_by_id(user_id).await
    }

    async fn get_user_by_username(&self, username: &str) -> PanelResult<UserResponse> {
        self.get_user_by_username(username).await
    }

    async fn get_users(&self, params: &GetUsersParams) -> PanelResult<UsersResponse> {
        self.get_users(params).await
    }

    async fn modify_user_by_id(&self, user_id: i64, change: &UserModify) -> PanelResult<UserResponse> {
        self.modify_user_by_id(user_id, change).await
    }

    async fn remove_user_by_id(&self, user_id: i64) -> PanelResult<()> {
        self.remove_user_by_id(user_id).await
    }

    async fn reset_user_data_usage_by_id(&self, user_id: i64) -> PanelResult<UserResponse> {
        self.reset_user_data_usage_by_id(user_id).await
    }

    async fn revoke_user_subscription_by_id(&self, user_id: i64) -> PanelResult<UserResponse> {
        self.revoke_user_subscription_by_id(user_id).await
    }

    async fn revoke_user_subscription_by_username(&self, username: &str) -> PanelResult<UserResponse> {
        self.revoke_user_subscription_by_username(username).await
    }

    async fn get_user_subscription_by_id(
        &self,
        user_id: i64,
        format: ConfigFormat,
    ) -> PanelResult<AnyPayload> {
        self.get_user_subscription_by_id(user_id, format).await
    }

    async fn get_user_sub_update_list_by_username(
        &self,
        username: &str,
        params: &PageParams,
    ) -> PanelResult<UserSubscriptionUpdateList> {
        self.get_user_sub_update_list_by_username(username, params).await
    }

    async fn get_user_usage_by_id(
        &self,
        user_id: i64,
        params: &UsageParams,
    ) -> PanelResult<UserUsageStatsList> {
        self.get_user_usage_by_id(user_id, params).await
    }

    async fn get_system_stats(&self, admin_username: Option<&str>) -> PanelResult<SystemStats> {
        self.get_system_stats(admin_username).await
    }

    /// Limited admins may only read the simple list; older panels only have the full one.
    async fn list_groups(&self) -> PanelResult<Vec<(i64, String)>> {
        match self.get_groups_simple(&SimpleListParams::all()).await {
            Ok(resp) => Ok(resp
                .groups
                .into_iter()
                .map(|group| (group.id, group.name))
                .collect()),
            Err(err) if matches!(err.status(), Some(403 | 404 | 405 | 422)) => Ok(self
                .get_all_groups(&GetGroupsParams::default())
                .await?
                .groups
                .into_iter()
                .map(|group| (group.id, group.name))
                .collect()),
            Err(err) => Err(err),
        }
    }

    /// Limited admins may only read the simple list; older panels only have the full one.
    async fn list_nodes(&self) -> PanelResult<Vec<(i64, String)>> {
        match self.get_nodes_simple(&SimpleListParams::all()).await {
            Ok(resp) => Ok(resp.nodes.into_iter().map(|node| (node.id, node.name)).collect()),
            Err(err) if matches!(err.status(), Some(403 | 404)) => Ok(self
                .get_nodes(&GetNodesParams::default())
                .await?
                .nodes
                .into_iter()
                .map(|node| (node.id, node.name))
                .collect()),
            Err(err) => Err(err),
        }
    }

    fn pasarguard(&self) -> PanelResult<&PanelClient> {
        Ok(self)
    }
}
