package net.spectators.mixin;

import net.minecraft.client.Minecraft;
import net.spectators.SpectatorsClient;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(Minecraft.class)
abstract class MinecraftMixin {
    @Inject(method = "tick", at = @At("TAIL"))
    private void spectators$tick(CallbackInfo ci) {
        SpectatorsClient.tick((Minecraft)(Object)this);
    }
}
