use std::collections::BTreeMap;

use super::Session;

pub(crate) struct ProviderAccountSelectionChanged(pub(crate) BTreeMap<String, (String, String)>);

impl Session {
    pub(crate) async fn inherit_provider_account_selections(
        &self,
        selections: BTreeMap<String, (String, String)>,
    ) {
        let mut state = self.state.lock().await;
        state.session_configuration.provider_account_selections = selections;
        state
            .session_configuration
            .provider_account_selection_changed = true;
    }

    pub(crate) async fn provider_account_selections(&self) -> BTreeMap<String, (String, String)> {
        self.state
            .lock()
            .await
            .session_configuration
            .provider_account_selections
            .clone()
    }

    pub(crate) async fn set_provider_account_selection(
        &self,
        provider_id: &str,
        selection: Option<(&str, &str)>,
    ) -> anyhow::Result<()> {
        if provider_id.is_empty() {
            anyhow::bail!("provider ID cannot be empty");
        }
        if let Some((account_id, kind)) = selection
            && (account_id.is_empty() || !matches!(kind, "oauth" | "apiKey"))
        {
            anyhow::bail!("invalid provider account selection");
        }
        let mut state = self.state.lock().await;
        let state_db = self
            .state_db()
            .ok_or_else(|| anyhow::anyhow!("thread account selection storage is unavailable"))?;
        state_db
            .set_thread_provider_account_selection(
                &self.thread_id.to_string(),
                provider_id,
                selection,
            )
            .await?;
        let selections = &mut state.session_configuration.provider_account_selections;
        if let Some((account_id, kind)) = selection {
            selections.insert(
                provider_id.to_string(),
                (account_id.to_string(), kind.to_string()),
            );
        } else {
            selections.remove(provider_id);
        }
        state
            .session_configuration
            .provider_account_selection_changed = true;
        Ok(())
    }
}
