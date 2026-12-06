<?php

namespace OxwireOracle;

use Livewire\Attributes\Validate;
use Livewire\Component;
use Livewire\Form;

final class CheckoutForm extends Form
{
    public string $email = 'shop@example.test';

    #[Validate('required|same:email', message: ['repeat.required' => 'Confirm your email.', 'repeat.same' => 'The emails must match.'])]
    public string $repeat = '';

    #[Validate]
    public array $items = [['name' => 'Alpha'], ['name' => 'Beta']];

    public int $boots = 0;
    public string $changed = '';

    protected function rules(): array
    {
        return ['items.*.name' => 'required'];
    }

    protected function messages(): array
    {
        return ['items.*.name.required' => 'Supply an :attribute.'];
    }

    protected function validationAttributes(): array
    {
        return ['items.*.name' => 'item name'];
    }

    protected function prepareForValidation($attributes)
    {
        foreach ($attributes['items'] as &$item) {
            $item['name'] = trim($item['name']);
        }

        return $attributes;
    }

    public function boot(): void
    {
        $this->boots++;
    }

    public function updated(string $path): void
    {
        $this->changed = $path;
    }

}

final class Checkout extends Component
{
    public CheckoutForm $form;

    public int $saved = 0;
    public string $validationTrace = '';
    #[Validate]
    public string $title = 'Starter';

    protected function rules(): array
    {
        return ['title' => $this->saved ? 'required|min:5' : 'required'];
    }

    protected function messages(): array
    {
        return ['title.required' => 'Enter the :attribute.', 'title.min' => 'Lengthen the :attribute.'];
    }

    protected function validationAttributes(): array
    {
        return ['title' => 'order title'];
    }


    public function save(): void
    {
        $this->validate();
        $this->saved++;
    }

    public function clear(): void
    {
        $this->resetValidation();
    }

    public function pick(): array
    {
        return $this->validateOnly('form.items.1.name', ['items.*.name' => 'required'], dataOverrides: [
            'items' => [['name' => ''], ['name' => '  Override  ']],
        ]);
    }

    public function project(bool $child_first): array
    {
        $items = [['name' => 'Alpha', 'extra' => true], ['name' => 'Beta', 'extra' => true]];
        $parent = ['items' => 'list'];
        $child = ['items.*.name' => 'required'];

        return \Illuminate\Support\Facades\Validator::make(
            ['items' => $items],
            $child_first ? $child + $parent : $parent + $child,
        )->validated();
    }

    public function missing(): void
    {
        $this->validateOnly('form.items.3.name', ['items.*.name' => 'required']);
    }

    public function updatingTitle(): void
    {
        $this->validationTrace = '';
    }

    public function exception($e): void
    {
        if ($e instanceof \Illuminate\Validation\ValidationException && $e->validator->errors()->has('title')) {
            $this->validationTrace .= 'exception;';
        }
    }

    public function updatedTitle(): void
    {
        $this->validationTrace .= 'updated';
    }

    public function custom(): void
    {
        $this->withValidator(function ($validator) {
            $validator->after(function ($validator) {
                $validator->errors()->add('title', 'Order held for review.');
                $validator->errors()->add('temporary', 'Not a public property.');
            });
        });
        $this->validateOnly('form.items.1.name');
        $this->validate();
    }

    public function set_bag(): string
    {
        $this->setErrorBag(['title' => ['Title kept.'], 'form.items.0.name' => ['First.'], 'form.items.1.name' => ['Second.']]);
        $this->addError('title', 'Title kept.');
        $this->resetErrorBag('form.items.*.name');
        return implode('|', $this->getErrorBag()->all());
    }

    public function render()
    {
        return view('checkout');
    }
}
