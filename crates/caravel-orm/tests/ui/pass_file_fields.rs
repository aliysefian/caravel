use caravel_orm::{AdminModel, sea_orm::entity::prelude::*};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, AdminModel)]
#[sea_orm(table_name = "things")]
#[admin(name = "Thing", slug = "things")]
pub struct Model {
    #[sea_orm(primary_key)] pub id: i32,
    #[admin(image, accept = "png, jpeg", max_bytes = 1_000)] pub picture: Option<String>,
    #[admin(file, accept = "pdf", label = "Contract")] pub document: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}
impl ActiveModelBehavior for ActiveModel {}

fn main() {
    let field = |name| Model::META.field(name).unwrap();
    let (picture, document) = (field("picture"), field("document"));
    assert_eq!((picture.accept, picture.max_bytes), (&["png", "jpg"][..], Some(1_000)));
    assert_eq!((document.accept, document.max_bytes), (&["pdf"][..], Some(5 * 1024 * 1024)));
    for f in [picture, document] {
        assert!(f.kind.is_file() && f.nullable && !f.editable && !f.sortable);
        assert_eq!(f.max_length, Some(200));
    }
}
