use caravel_orm::AdminModel;

#[derive(AdminModel)]
#[admin(name = "Thing", slug = "things")]
pub struct Model {
    pub id: i32,
}

fn main() {}
