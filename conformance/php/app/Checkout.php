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
        if ($this->title === 'Invalid declaration') {
            return ['title' => 'required', 'undeclared' => 'required'];
        }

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

    public function projection_shapes(): array
    {
        $items = ['a' => 'Alpha', 'b' => 'Beta'];
        $cases = [
            [[], ['items' => 'list', 'items.*.name' => 'required']],
            [[['details' => []]], ['items' => 'list', 'items.*.details.*.name' => 'required']],
            [$items, ['items' => 'array:a,b', 'items.a' => 'required']],
            [$items, ['items' => 'required', 'items.a' => 'required']],
            [$items, ['items' => 'array', 'items.a' => 'required']],
            [
                ['a.b' => ['name' => 'kept', 'extra' => true]],
                ['items' => 'array', 'items.*.name' => 'required|max:4'],
            ],
        ];

        return array_map(fn ($case) => \Illuminate\Support\Facades\Validator::make(
            ['items' => $case[0]],
            $case[1],
        )->validated(), $cases);
    }

    public function callback_timing(): array
    {
        $this->addError('title', 'Keep this error on setup failure.');
        $calls = 0;
        $this->withValidator(function ($validator) use (&$calls) {
            $calls++;
            $validator->after(function () use (&$calls) {
                $calls += 10;
            });
        });

        try {
            $this->validateOnly('title', ['undeclared' => 'required']);
        } catch (\Exception $e) {
            if ($e->getMessage() !== 'No property found for validation: [undeclared]') {
                throw $e;
            }
        }

        $afterSetup = $calls;
        $preserved = $this->getErrorBag()->has('title');
        $this->validate();
        $afterCheck = $calls;
        $this->validate();

        return [$afterSetup, $preserved, $afterCheck, $calls];
    }

    public function missing(): void
    {
        $this->validateOnly('form.items.3.name', ['items.*.name' => 'required']);
    }

    public function updatingTitle(): void
    {
        $this->validationTrace = '';
    }

    public function exception($e, $stopPropagation): void
    {
        if ($e->getMessage() === 'No property found for validation: [undeclared]') {
            $this->validationTrace .= 'setup exception;';
            $stopPropagation();
        }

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
