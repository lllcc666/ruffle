use crate::avm2::Error;
use crate::avm2::activation::Activation;
use crate::avm2::function::FunctionArgs;
use crate::avm2::value::Value;

pub use crate::avm2::object::dictionary_allocator;

pub fn init_weak_keys<'gc>(
    activation: &mut Activation<'_, 'gc>,
    this: Value<'gc>,
    _args: FunctionArgs<'_, 'gc>,
) -> Result<Value<'gc>, Error<'gc>> {
    let object = this.as_object().unwrap();
    let dictionary = object.as_dictionary_object().unwrap();
    if !dictionary.has_weak_keys() {
        activation.context.avm2.register_weak_dictionary(object);
    }
    dictionary.init_weak_keys(activation.gc());
    Ok(Value::Undefined)
}
