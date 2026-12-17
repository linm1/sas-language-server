proc logistic data=a descending; model y(event="1") = x1 x2|x3 @2 / selection=stepwise; output out=o p=pred; run;
