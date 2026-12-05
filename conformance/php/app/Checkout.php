<?php

namespace OxwireOracle;

use Livewire\Attributes\Validate;
use Livewire\Component;
use Livewire\Form;

final class CheckoutForm extends Form
{
    public string $email = 'shop@example.test';

    #[Validate('required|same:email', message: ['required' => 'Confirm your email.', 'same' => 'The emails must match.'])]
    public string $repeat = '';
}

final class Checkout extends Component
{
    public CheckoutForm $form;

    public int $saved = 0;

    public function save(): void
    {
        $this->form->validate();
        $this->saved++;
    }

    public function clear(): void
    {
        $this->resetValidation();
    }

    public function render()
    {
        return view('checkout');
    }
}
