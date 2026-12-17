proc glm data=a; class trt; model y = trt x trt*x / solution ss3; lsmeans trt / pdiff adjust=tukey; contrast "c" trt 1 -1 0; run; quit;
