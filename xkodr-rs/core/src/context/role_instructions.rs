use super::ContextualUserFragment;

pub(crate) struct RoleInstructions(pub(crate) String);

impl ContextualUserFragment for RoleInstructions {
    fn role(&self) -> &'static str {
        "developer"
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn body(&self) -> String {
        self.0.clone()
    }

    fn type_markers() -> (&'static str, &'static str) {
        ("", "")
    }
}
