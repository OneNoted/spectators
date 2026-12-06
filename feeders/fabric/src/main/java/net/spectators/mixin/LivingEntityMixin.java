package net.spectators.mixin;

import net.minecraft.client.player.LocalPlayer;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.item.component.SwingAnimation;
import net.spectators.SpectatorsClient;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

@Mixin(LivingEntity.class)
abstract class LivingEntityMixin {
    @Inject(method = "swing", at = @At("RETURN"))
    private void spectators$swing(InteractionHand hand, SwingAnimation animation, boolean broadcast,
                                  CallbackInfoReturnable<Boolean> ci) {
        if ((Object)this instanceof LocalPlayer && ci.getReturnValueZ()) SpectatorsClient.swing();
    }
}
