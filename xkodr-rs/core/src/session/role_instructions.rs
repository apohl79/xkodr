use crate::session::session::Session;

impl Session {
    pub(crate) async fn set_role_instructions(
        &self,
        role_instructions: Option<String>,
    ) -> Result<(), String> {
        if role_instructions
            .as_ref()
            .is_some_and(|text| text.len() > 10_000)
        {
            return Err("role instructions must not exceed 10,000 bytes".to_string());
        }
        self.state.lock().await.role_instructions =
            role_instructions.filter(|text| !text.is_empty());
        Ok(())
    }

    pub(crate) async fn role_instructions(&self) -> Option<String> {
        self.state.lock().await.role_instructions.clone()
    }
}
