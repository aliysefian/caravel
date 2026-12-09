use caravel_rest::permission::{Operation, Permission};
use caravel_rest::ModelResource;
use sea_orm::ActiveValue::Set;

use super::models;
use super::permissions::SignedInReadGrantedWrite;
use super::serializers::{{{Model}}Create, {{Model}}Patch, {{Model}}Response, {{Model}}Update};
use super::services;

pub struct {{Model}}Resource;

impl ModelResource for {{Model}}Resource {
    type Model = models::Model;
    type Active = models::ActiveModel;
    type Pk = i32;
    type Create = {{Model}}Create;
    type Update = {{Model}}Update;
    type Patch = {{Model}}Patch;
    type Response = {{Model}}Response;

    fn to_response(&self, m: &models::Model) -> {{Model}}Response {
        {{Model}}Response::from(m)
    }

    fn create(&self, dto: {{Model}}Create) -> models::ActiveModel {
        models::ActiveModel {
            title: Set(services::normalize_title(&dto.title)),
            body: Set(dto.body),
            done: Set(false),
            ..Default::default()
        }
    }

    fn update(&self, a: &mut models::ActiveModel, dto: {{Model}}Update) {
        a.title = Set(services::normalize_title(&dto.title));
        a.body = Set(dto.body);
        a.done = Set(dto.done);
    }

    fn patch(&self, a: &mut models::ActiveModel, dto: {{Model}}Patch) {
        if let Some(t) = dto.title.value() {
            a.title = Set(services::normalize_title(t));
        }
        if let Some(b) = dto.body.value() {
            a.body = Set(b.clone());
        }
        if let Some(d) = dto.done.value() {
            a.done = Set(*d);
        }
    }

    fn permission(&self, _op: Operation) -> &dyn Permission {
        &SignedInReadGrantedWrite
    }
}
