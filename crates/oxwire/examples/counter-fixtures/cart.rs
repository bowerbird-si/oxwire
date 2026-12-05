use std::sync::atomic::{AtomicU32, Ordering};

use oxwire::prelude::*;

#[oxwire::component(view = "counter-fixture::cart")]
#[derive(Serialize, Deserialize)]
struct Cart {
    quantity: u32,
    #[wire(skip)]
    reads: AtomicU32,
}

impl Default for Cart {
    fn default() -> Self {
        Self {
            quantity: 2,
            reads: AtomicU32::new(0),
        }
    }
}

#[oxwire::actions]
impl Cart {
    #[computed]
    fn total(&self) -> u32 {
        self.quantity * 10 + self.reads.fetch_add(1, Ordering::Relaxed)
    }

    #[computed(persist)]
    fn pinned(&self) -> u32 {
        self.quantity * 2
    }

    #[computed(cache, key = "cart-shared")]
    fn shared(&self) -> u32 {
        self.quantity * 3
    }

    pub async fn add(&mut self, #[cx] cx: &mut Cx) -> Result<Value> {
        let total = cx.computed(self, "total").await?;
        self.quantity += 1;
        Ok(total)
    }

    pub async fn renew(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        self.quantity += 1;
        cx.forget_computed("pinned").await?;
        cx.forget_computed("shared").await?;
        Ok(())
    }

    pub fn clear(&mut self) -> Result<()> {
        self.reset(&["quantity"])
            .map_err(|error| laravel::Error::new(500, error))
    }
}
