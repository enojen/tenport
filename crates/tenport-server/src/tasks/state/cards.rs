use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::TaskState;
use crate::events::EventId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Card {
    #[schema(value_type = String)]
    pub card: EventId,
    pub question: String,
    pub options: Vec<String>,
    pub answer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OpenCard {
    #[schema(value_type = String)]
    pub card: EventId,
    pub question: String,
    pub options: Vec<String>,
}

#[derive(Deserialize)]
pub(in crate::tasks) struct CardQuestion {
    question: String,
    options: Vec<String>,
}

#[derive(Deserialize)]
pub(in crate::tasks) struct CardAnswer {
    card: String,
    answer: String,
}

impl TaskState {
    pub(super) fn add_card(&mut self, card: EventId, question: CardQuestion) {
        self.cards.push(Card {
            card,
            question: question.question,
            options: question.options,
            answer: None,
        });
    }

    pub(super) fn answer_card(&mut self, answered: CardAnswer) {
        for card in &mut self.cards {
            if card.card.to_string() == answered.card {
                card.answer = Some(answered.answer.clone());
            }
        }
    }

    pub fn open_card(&self) -> Option<OpenCard> {
        let open = self.cards.iter().rev().find(|card| card.answer.is_none())?;
        Some(OpenCard {
            card: open.card,
            question: open.question.clone(),
            options: open.options.clone(),
        })
    }
}
